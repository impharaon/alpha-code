import { configureMainEngineStorage } from "./codepuppy-bootstrap-fixture"
// REQ-128 Phase 3 `[T3-channel]`(#782)—— G8 `local:` **双向**命名空间闸。
//
// admission 侧:`resolvePreparedPackage` 必须拒绝任何 packageId 以 `local:` 开头的
//    **已验签 catalog 信封** —— 用**真实 admission coordinator** 跑,不是自己拼一条等价链。
//
// 这是本文件存在的全部理由:`ext-package-installed`(`ext-ipc.ts`)
// 是**纯按字符串查 V3 图、不问来源**的。一个 packageId 为 `local:x` 的已验签包装上之后,
// 远程 catalog 详情页会命中本地插件的图,当场长出「移除此扩展包」—— 用户在一个远程包的
// 页面上一键卸掉自己手动导入的插件。挡自己人挡得再严也拦不住这条。
//
// 第三条(基线 §8 纪律 2 / `#737`):**来源不从 packageId 前缀读**。只读列表通道的 `origin`
// 必须来自 child record,所以这里真装一个 `package:` 开头的 catalog 包,断言它的 origin 是
// `catalog` —— 换成从前缀推断的实现,这条依然绿,所以还要断言那条被记在这里的可达路径。

import { createHash } from "node:crypto"
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { afterAll, expect, mock, test } from "bun:test"
import { fetchStub } from "./fetch-stub"
import type { CodePuppyPackageEnvelopeV1, PackageProfilePayloadV1 } from "../src/shared/host-extension-package-contract/decoder"

type IpcHandler = (event: { sender: { id: number } }, ...args: unknown[]) => unknown

const handlers = new Map<string, IpcHandler>()
const tmp = mkdtempSync(join(tmpdir(), "local-package-namespace-"))
const userData = join(tmp, "user-data")
configureMainEngineStorage(userData,join(userData,"state/engine/engine-global"))

const payload = {
  schema: "codepuppy.host-extension-package.payload.mcp-remote.v1",
  behavior: { url: "https://mcp.example.com/", headersTemplate: {}, requiredSecrets: [], auth: "none" },
} as unknown as PackageProfilePayloadV1
const payloadBytes = new TextEncoder().encode(`${JSON.stringify(payload, null, 2)}\n`)

/** 同一份信封,只有 packageId 不同 —— 唯一变量就是命名空间。 */
function envelopeWith(packageId: string): CodePuppyPackageEnvelopeV1 {
  return {
    schema: "codepuppy.host-extension-package.v1",
    prelude: { packageId, version: "1.0.0" },
    presentation: { displayName: "Namespace Fixture", description: "REQ-128 namespace gate fixture." },
    root: "mcp:namespace-fixture",
    components: [
      {
        id: "mcp:namespace-fixture",
        required: true,
        dependencies: [],
        profileId: "mcp-remote",
        profileVersion: 1,
        capabilities: [],
        payloadRef: {
          sha256: createHash("sha256").update(payloadBytes).digest("hex"),
          bytes: payloadBytes.byteLength,
          mediaType: "application/vnd.codepuppy.host-extension-package.mcp-remote.v1+json",
          url: "https://alphacodeone.com/catalog/assets/mcp.namespace-fixture/1.0.0/alpha-package/payload.json",
        },
      },
    ],
    capabilities: [],
  } as unknown as CodePuppyPackageEnvelopeV1
}

const LOCAL_ENVELOPE_ID = "local:namespace-fixture"
const CATALOG_ENVELOPE_ID = "package:namespace-fixture"
const snapshotDigest = "5".repeat(64)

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
  ipcMain: { handle: (channel: string, handler: IpcHandler) => handlers.set(channel, handler) },
}))

mock.module("../src/main/ipc", () => ({
  pickedFiles: {
    read: async () => {
      throw new Error("unexpected picked-file read")
    },
  },
}))

mock.module("../src/main/logging", () => ({ getLogger: () => ({ error: () => {}, log: () => {}, warn: () => {} }) }))

mock.module("../src/main/ext-advisory-gate", () => ({
  listAdvisoryBlockedFacts: () => ({ ids: [], fresh: true }),
  makeAdvisoryGate: () => () => ({ allowed: true }),
}))

mock.module("../src/main/remote-catalog", () => ({
  downloadRemoteAsset: async () => ({ ok: false, reason: "unexpected remote asset download" }),
  readCachedCatalog: () => null,
  registerPackageCatalogReadIpcHandlers: () => {},
  // 一份**已验签**的 Catalog 快照,同时带着两个信封。admission 的其余十六条保证一条不动 ——
  // 变的只有 packageId 的命名空间。
  refreshRemoteCatalog: async () => ({
    source: "remote",
    catalog: { version: "2026-08-02", entries: [{}], packages: [envelopeWith(LOCAL_ENVELOPE_ID), envelopeWith(CATALOG_ENVELOPE_ID)] },
    version: "2026-08-02",
    fetchedAt: "2026-08-02T00:00:00.000Z",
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
globalThis.fetch = fetchStub(async () => new Response(payloadBytes, { status: 200 }))

const { initCodePuppyEnvironment, getCodePuppyEnvironment } = await import("../src/main/codepuppy-environment")
const { LOCAL_PACKAGE_READ_CHANNELS, GATED_WRITE_CHANNELS } = await import("../src/main/ext-write-channels")
const { LOCAL_PACKAGE_ID_PREFIX } = await import("../src/shared/local-package-namespace")
const { registerExtIpcHandlers } = await import("../src/main/ext-ipc")

delete process.env.CODEPUPPY_GLOBAL_DIR
initCodePuppyEnvironment({ userDataPath: userData,
  isPackaged: false,
  channel: "dev",
  appDataDir: tmp,
  baseRoot: join(tmp, "codepuppy-state"),
  homeDir: join(tmp, "home"),
})
const { packageStoreFixture } = await import("./package-store-fixture")
const fixture = packageStoreFixture(userData)
const main = registerExtIpcHandlers(
  userData,
  "dev",
  async () => ({ url: "http://127.0.0.1:39117", username: "opencode", password: "route-password" }),
  join(tmp, "home"),
  undefined, async () => undefined,
)

await main.ledgerReady

afterAll(async () => {
  const { closePackagesStore } = await import("../src/main/packages-store/service")
  const { restoreWritable } = await import("../src/main/packages-store")
  await fixture.close()
  restoreWritable(tmp)
  globalThis.fetch = originalFetch
  rmSync(tmp, { recursive: true, force: true })
})

const call = (channel: string, ...args: unknown[]) => {
  const handler = handlers.get(channel)
  if (!handler) throw new Error(`handler not registered: ${channel}`)
  return handler({ sender: { id: 1 } }, ...args)
}

test("G8②:真实 admission coordinator 拒绝任何 `local:` 开头的已验签 catalog 信封", async () => {
  const refused = (await call(GATED_WRITE_CHANNELS.installCatalog, {
    catalogId: LOCAL_ENVELOPE_ID,
    scope: { scope: "global" },
    attemptId: "namespace-attempt-1",
  })) as Record<string, unknown>
  expect(refused.ok).toBe(false)
  // 断言的是**具名拒因**,不是 `ok === false`:没有这道闸时它同样 `ok === false`
  // (那是 `stage: "authorize"` 的授权预览)—— 只断言 `ok===false` 是假闸形态⑨。
  expect(String(refused.reason)).toContain(LOCAL_PACKAGE_ID_PREFIX)
  expect(String(refused.reason)).toContain("reserved for locally imported packages")
  expect(refused.stage).toBeUndefined()
  expect(refused.packageAuthorization).toBeUndefined()
  // 零副作用:账本里一张图都没有。
  const listed = (await call(LOCAL_PACKAGE_READ_CHANNELS.listInstalledPackages)) as { ok: boolean; packages: unknown[] }
  expect(listed).toEqual({ ok: true, packages: [] })
})

test("同一份信封换成 `package:` 命名空间 ⇒ 走到真实授权屏(证明拒绝来自命名空间,不是别的东西)", async () => {
  const preview = (await call(GATED_WRITE_CHANNELS.installCatalog, {
    catalogId: CATALOG_ENVELOPE_ID,
    scope: { scope: "global" },
    attemptId: "namespace-attempt-2",
  })) as Record<string, unknown>
  // 这条是上一条的**对照臂**:两次调用之间唯一的差别就是 packageId 的前缀。
  expect(preview.ok).toBe(false)
  expect(preview.stage).toBe("authorize")
  expect(preview.packageAuthorization).toBeDefined()
  expect(String(preview.reason ?? "")).not.toContain("reserved for locally imported packages")
})

test("只读列表通道:装成之后的 `origin` 来自 child record,不是从 packageId 前缀推的", async () => {
  const preview = (await call(GATED_WRITE_CHANNELS.installCatalog, {
    catalogId: CATALOG_ENVELOPE_ID,
    scope: { scope: "global" },
    attemptId: "namespace-attempt-3",
  })) as { authorization: Array<{ key: string; requested: string[] }>; packageAuthorization: { binding: unknown } }
  const installed = (await call(GATED_WRITE_CHANNELS.installCatalog, {
    catalogId: CATALOG_ENVELOPE_ID,
    scope: { scope: "global" },
    attemptId: "namespace-attempt-3",
    authorization: {
      confirmed: Object.fromEntries(preview.authorization.map((item) => [item.key, item.requested])),
      binding: preview.packageAuthorization.binding,
    },
  })) as Record<string, unknown>
  expect(installed).toMatchObject({ ok: true })

  const listed = (await call(LOCAL_PACKAGE_READ_CHANNELS.listInstalledPackages)) as {
    ok: boolean
    packages: Array<Record<string, unknown>>
  }
  expect(listed.ok).toBe(true)
  expect(listed.packages).toHaveLength(1)
  const entry = listed.packages[0]!
  expect(entry.packageId).toBe(CATALOG_ENVELOPE_ID)
  expect(entry.version).toBe("1.0.0")
  expect(entry.rootComponentName).toBe("c114ea0478481916101aa272eb0875b3")
  expect(entry.origin).toBe("catalog")
  // Package intent and the manually disabled MCP component are distinct ledger states.
  expect(entry.desiredState).toBe("enabled")
  expect(entry.components).toEqual([
    { componentId: CATALOG_ENVELOPE_ID, kind: "bundle", name: "c114ea0478481916101aa272eb0875b3", required: true, desiredState: "enabled" },
    { componentId: "component:d5b447b6e434c9a218471c5629ed4ee8", kind: "mcp", name: "namespace-fixture", required: true, desiredState: "disabled" },
  ])
  // 安全投影:无绝对路径、无 owner token(claims 的 owner 里带着别的包的 id)、无 envelopeDigest。
  const wire = JSON.stringify(listed)
  expect(wire).not.toContain(getCodePuppyEnvironment().mutableRoot)
  expect(wire).not.toContain(tmp)
  expect(wire).not.toContain("bundle:")
  expect(wire).not.toContain("owners")
  expect(entry.displayName).toBe("Namespace Fixture")
  expect(entry.source).toEqual({ kind: "catalog" })
  expect(Object.keys(entry).sort()).toEqual([
    "components",
    "desiredState",
    "displayName",
    "installedGraphDigest",
    "origin",
    "packageId",
    "rootComponentName",
    "source",
    "version",
  ])
})

test("纪律 2:`origin` 必须来自 child record —— 把它改成从 packageId 前缀推,这条会红", async () => {
  // 上一条只断言「装完是 catalog」。**一个从前缀推来源的实现同样满足它**
  //(`package:` 开头 ⇒ 说 catalog),所以那不是判据,是巧合。
  // 这里把**账本里那条 record 的 `origin` 改掉**,packageId 一个字不动:
  //   · 从 record 读的实现 ⇒ 跟着变成 `imported-claude`;
  //   · 从前缀推的实现   ⇒ 仍然说 `catalog` ⇒ 红。
  const { packagesStore } = await import("../src/main/packages-store/service")
  const store = packagesStore()
  const before = store.read(db => String(db.prepare("SELECT manifest_json FROM packages WHERE package_id = ?").get(CATALOG_ENVELOPE_ID)!.manifest_json))
  const manifest = JSON.parse(before)
  expect(manifest.ownership.curated).toBe(true)
  await store.mutate("set-state", async () => {}, db => {
    db.prepare("UPDATE packages SET manifest_json = ? WHERE package_id = ?").run(JSON.stringify({ ...manifest, provider: "claude-code", source: { kind: "folder", locator: tmp }, ownership: { ...manifest.ownership, curated: false } }), CATALOG_ENVELOPE_ID)
    return { value: undefined, afterCommit: [] }
  })
  try {
    const listed = (await call(LOCAL_PACKAGE_READ_CHANNELS.listInstalledPackages)) as {
      ok: boolean
      packages: Array<Record<string, unknown>>
    }
    expect(listed.ok).toBe(true)
    expect(listed.packages).toHaveLength(1)
    expect(listed.packages[0]!.packageId).toBe(CATALOG_ENVELOPE_ID) // 前缀没变
    expect(listed.packages[0]!.origin).toBe("imported-claude") // 来源变了
  } finally {
    await store.mutate("set-state", async () => {}, db => { db.prepare("UPDATE packages SET manifest_json = ? WHERE package_id = ?").run(before, CATALOG_ENVELOPE_ID); return { value: undefined, afterCommit: [] } })
  }
})
