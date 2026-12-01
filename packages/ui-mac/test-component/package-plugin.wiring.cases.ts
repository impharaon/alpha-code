import { normalizeEngineConfigDocument } from "./codepuppy-bootstrap-fixture"
import { readCredentialTable, credentialLayout } from "../src/main/codepuppy-secret-files"
// REQ-128 Phase 4 `#809` —— managed OpenCode Plugin 的**生产接线**闸。
//
// 判据不是「builder 能拼出几条 item」——那是单元测试。判据是走 `registerExtIpcHandlers` 注册的
// 真通道:真已验 Catalog → 真 admission → 真 `runExtensionTransaction` → 真 config switch → 真 V3
// 账本;卸载同样走真 `ext-uninstall-package`。一条注入 helper 都不传给 admission
// (不传 `deps.fetchAsset`,只替换 `globalThis.fetch`)—— 注入态下把生产那条取用/复验删掉也全绿。
//
// 本文件回答四件事,每件都是本票的一条退出条件:
//   ① **五个 profile 各自路由到不同的具名 builder**(§5 第 7 类 A 的行为半场:一次真安装的计划
//      里同时出现四个 builder 的特征 item;表对了而分派仍是 `else → mcp` 的实现在这里必红);
//   ② **file item key 恰是 `plugin--<name>--f<i>`**(否则 `ext-health-probe-router.ts:40-41`
//      fail-closed 拒掉整次安装);
//   ③ **经生产 install 真写盘后**,读回真实 `codepuppy.jsonc`,断言 `plugin[]` 里那一条是 managed
//      wrapper 的**精确绝对路径**、满足目录圈禁、且**不存在**任何同名的 legacy/npm 条目;
//   ④ 整包卸载后**四条一起**:目录 / `plugin[]` / grants / **账本记录**。第四条走**生产卸载后
//      重读账本**,不断言中间那份 mutation 的 `graphAfter === null`(那是自己拼等价链)。

import { codepuppyBootstrap } from "@opencode/util/codepuppy-bootstrap"
import { createHash } from "node:crypto"
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { parse } from "jsonc-parser"
import { afterAll, expect, mock, test } from "bun:test"
import type { PackageAdmissionPreviewV1 } from "../src/shared/package-admission"


import { LEAF_MCP_LOCAL_ID, LEAF_MCP_REMOTE_ID, LEAF_PLUGIN_ID, LEAF_SKILL_ID, PLUGIN_ASSET_URL, PLUGIN_KIT_PACKAGE_ID, pluginKitFixture, ROOT_AGENT_ID, type PluginKitFixture } from "./package-plugin.fixture"

type IpcHandler = (event: { sender: { id: number } }, ...args: unknown[]) => unknown

const handlers = new Map<string, IpcHandler>()
const tmp = mkdtempSync(join(tmpdir(), "req128-809-plugin-"))
const userData = join(tmp, "user-data")
const snapshotDigest = "7".repeat(64)

let fixture: PluginKitFixture = pluginKitFixture()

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

// 只替换**网络那一段**。目录读通道的注册与安全视图投影仍走真实现。
// ⚠️ 函数值必须在 `mock.module` **之前**存进独立 const:`mock.module` 就地改写模块命名空间对象,
// 注册之后再从命名空间取那个名字拿到的是包装器自己 ⇒ 无限自递归。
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
      catalog: { version: "2026-08-03", entries: [], packages: [fixture.envelope] },
      version: "2026-08-03",
      fetchedAt: "2026-08-03T00:00:00.000Z",
      via: "channel-dev",
      channel: "dev",
      snapshotDigest,
    } as never),
}))

mock.module("../src/main/ext-mcp-activation", () => ({
  verifyInstalledMcp: async (name: string) => ({ reference: name, status: "connected" }),
  probeProjectMcpActivation: async () => "unverifiable" as const,
}))

const sha = (bytes: Uint8Array) => createHash("sha256").update(bytes).digest("hex")

const originalFetch = globalThis.fetch
globalThis.fetch = (async (input: string | URL | Request, init?: RequestInit) => {
  expect(init?.redirect).toBe("error")
  const url = String(input)
  fetchedUrls.push(url)
  if (url.endsWith("/codepuppy-package/payload.json")) {
    const component = fixture.envelope.components.find((entry) => entry.payloadRef.url === url)
    if (!component) throw new Error(`unexpected payload fetch: ${url}`)
    return new Response(fixture.payloadByDigest.get(component.payloadRef.sha256)!.slice(), { status: 200 })
  }
  const asset = fixture.assetByUrl.get(url)
  if (!asset) throw new Error(`unexpected asset fetch: ${url}`)
  return new Response(asset.slice(), { status: 200 })
}) as typeof fetch

const { registerExtIpcHandlers } = await import("../src/main/ext-ipc")
const { packageStoreFixture } = await import("./package-store-fixture")
const ledger = packageStoreFixture(userData)
const { decodePackageEnvelopeHeaderV1 } = await import(
  "../src/shared/host-extension-package-contract/decoder"
)

registerExtIpcHandlers(
  userData,
  "dev",
  async () => ({ url: "http://127.0.0.1:39121", username: "opencode", password: "route-password" }),
  join(tmp, "home"),
  undefined, async () => undefined,
)

afterAll(async () => {
  await ledger.close()
  globalThis.fetch = originalFetch
  rmSync(tmp, { recursive: true, force: true })
})

const root = () => ledger.paths.engine
const configPath = () => join(root(), "codepuppy.jsonc")
const ledgerPath = () => join(root(), "installs.json")
async function resetDisk() {
  await ledger.store.mutate("uninstall", async () => {}, db => { db.prepare("DELETE FROM packages").run(); return { value: undefined, afterCommit: [{ kind: "runtime-snapshot" }, { kind: "gc" }] } })
  fixture = pluginKitFixture()
  fetchedUrls.length = 0
  logLines.length = 0
}
async function install(attemptId: string) {
  const handler = handlers.get("ext-install-catalog")
  if (!handler) throw new Error("ext-install-catalog handler was not registered")
  const intent = { catalogId: PLUGIN_KIT_PACKAGE_ID, scope: { scope: "global" as const }, attemptId }
  const staged = (await handler({ sender: { id: 1 } }, intent)) as {
    ok: false
    stage?: string
    authorization?: Array<{ key: string; requested: string[] }>
    packageAuthorization?: PackageAdmissionPreviewV1
    reason?: string
  }
  if (staged.stage !== "authorize" || !staged.packageAuthorization) return { staged, result: staged as unknown }
  const result = await handler(
    { sender: { id: 1 } },
    {
      ...intent,
      authorization: {
        confirmed: Object.fromEntries(staged.authorization!.map((item) => [item.key, item.requested])),
        binding: staged.packageAuthorization.binding,
      },
    },
  )
  return { staged, result }
}

const pluginRefusalCases = [
  {
    label: "Phase 4 原样(声明 engine:config / engine:plugin)",
    fixtureOptions: undefined,
    // 文法收回原样之后,带冒号的 token 结构上进不了信封 —— header 阶段就停。
    reason: "package-invalid",
    contractErrorNeedle: "capabilities[0]: invalid format",
  },
  {
    label: "只踩 profile 注册表(不声明任何 capability)",
    fixtureOptions: { pluginWithoutCapabilities: true },
    // 未登记 profile 落在 support 阶段;组件是 required ⇒ 整包停,而不是跳过这一个组件。
    reason: "package-host-update-required",
    contractErrorNeedle: "unsupported profile opencode-plugin@1",
  },
] as const

for (const item of pluginRefusalCases) {
  test(`带 opencode-plugin 组件的包(${item.label}):生产 IPC 路径整包拒绝,第三方 JS 一个字节都没取过,盘面零变更`, async () => {
    await resetDisk()
    if (item.fixtureOptions) fixture = pluginKitFixture(item.fixtureOptions)

    // ① 合同层:同一份信封字节,生产 decoder 说得出拒在哪。这半边是「具名」——
    //    只断 IPC 的 reason code 的话,任何一种解码失败都长一个样。
    const header = decodePackageEnvelopeHeaderV1(
      new TextEncoder().encode(`${JSON.stringify(fixture.envelope)}\n`),
    )
    expect(header.ok).toBe(false)
    if (header.ok) return
    const errors = header.errors.join("\n")
    expect(errors).toContain(item.contractErrorNeedle)
    // 报的是**那个 plugin 组件**,不是随便哪一个:四个正常 profile 的组件一个都不该出现在错误里。
    const pluginIndex = fixture.envelope.components.findIndex((entry) => entry.id === LEAF_PLUGIN_ID)
    expect(pluginIndex).toBeGreaterThanOrEqual(0)
    expect(errors).toContain(`envelope.components[${pluginIndex}]`)
    for (const other of [ROOT_AGENT_ID, LEAF_SKILL_ID, LEAF_MCP_LOCAL_ID, LEAF_MCP_REMOTE_ID]) {
      const index = fixture.envelope.components.findIndex((entry) => entry.id === other)
      expect(errors, other).not.toContain(`envelope.components[${index}]`)
    }

    // ② 生产 IPC 路径:拒绝发生在**授权之前**。`install()` 只有在拿到 stage="authorize" 时才会
    //    发第二次请求,所以这里 staged 就是终态 —— 用户不该被问「要不要授权一个装不了的东西」。
    const { staged, result } = await install("plugin-kit-sealed")
    expect(staged.stage).not.toBe("authorize")
    expect(result).toMatchObject({ ok: false })
    // reason code 写死字面量,不从被测对象派生:两档输入落在**不同**的拒绝分支上,
    // 把其中一档悄悄改成另一档(或改成「可装」)在这里红。
    expect((result as { reason: string }).reason).toBe(item.reason)

    // ③ 位置承诺:拒在**资产取用之前**。payload.json 会被取(admission 要先看懂这个包是什么),
    //    但那份会被引擎执行的 JS 一个字节都不该下载。把拒绝挪到 builder 里仍然会通过上面的
    //    断言,却过不了这一条。
    expect(fetchedUrls).not.toContain(PLUGIN_ASSET_URL)
    // 连计划都没构造:`runExtensionTransaction` 从未被调用。
    expect(ledger.store.read(db => db.prepare("SELECT count(*) AS total FROM packages").get()?.total)).toBe(0)

    // ④ 盘面零变更(四个面)。`plugins/` 与 `ext-store/` 一起断,因为「拒了但已经落了目录/授权账」
    //    是这类拒绝最常见的半态。
    expect(existsSync(configPath())).toBe(false)
    expect(existsSync(ledgerPath())).toBe(false)
    expect(existsSync(join(root(), "plugins"))).toBe(false)
    expect(existsSync(join(root(), "ext-store"))).toBe(false)
  })
}

test("对照:同一个包去掉 plugin 组件后照常装成 —— 四个 profile 各自路由到自己的 builder,且 plugin[] 全程没长出来", async () => {
  await resetDisk()
  fixture = pluginKitFixture({ withoutPlugin: true })
  const { result } = await install("plugin-kit-without-plugin")
  expect(result).toMatchObject({ ok: true, kind: "agent", name: "plugin-kit-root" })
  expect(ledger.store.read(db => db.prepare("SELECT entry_id FROM components ORDER BY entry_id").all().map(row => String(row.entry_id)))).toEqual(
    [ROOT_AGENT_ID, LEAF_SKILL_ID, LEAF_MCP_LOCAL_ID, LEAF_MCP_REMOTE_ID].sort(),
  )

  const { installedPackages } = await import("../src/main/packages-store/queries")
  const installed = installedPackages().find(item => item.manifest.id === PLUGIN_KIT_PACKAGE_ID)!
  expect(installed.manifest.entries.map(entry => entry.kind).sort()).toEqual(["agent", "mcp", "mcp", "skill"])
  expect(installed.manifest.risk.hostCode).toBe(false)
  expect(JSON.parse(readFileSync(ledger.paths.runtimeSnapshot, "utf8")).packages[0].hostCode).toBe(false)
  expect(existsSync(join(root(), "plugins"))).toBe(false)
})

test("@codepuppy/ext 不受影响:引擎侧接缝走 start() 的 config.content,与磁盘 plugin[] 无关", async () => {
  await resetDisk()
  // 生产注入面(`injectCodePuppyConfig`)在 sidecar 里跑,这里只需证明它**不经过**被封死的那条路:
  // 它把 alpha 自己的 ext 路径合进交给引擎的配置对象,磁盘上的 codepuppy.jsonc 一个字节都不写。
  // `#1662`(OpenCode 2,`#1667` L5):注入产物不再写进 OPENCODE_CONFIG_CONTENT,而是作为结果里的 `config.content`
  // 由 sidecar 放进 `start()` 的选项(engine-server-options.ts);2.x 的键是 `plugins`(复数),治理底线还会追加
  // 一条以 `-` 开头的移除指令(`-opencode.config.compatibility`),它不是插件。
  const { injectCodePuppyConfig } = await import("../src/main/codepuppy-config-injection")
  const extPath = join(tmp, "codepuppy-ext")
  mkdirSync(extPath, { recursive: true })
  writeFileSync(join(extPath, "server.js"), "export default {}\n")
  const { publishMainBootstrap, unpublishTestBootstrap } = await import("./codepuppy-bootstrap-fixture")
  publishMainBootstrap({ userData }) // sidecar 在注入之前发布启动文档(`#1698`)
  // main 在 fork 前写种子与显式文件(SPEC-engine-config-fence BR-03),sidecar 再注入
  const { writeEngineConfigForFork } = await import("../src/main/engine-explicit-config")
  writeEngineConfigForFork(codepuppyBootstrap(), readCredentialTable(credentialLayout({ userDataPath: (codepuppyBootstrap()).paths.userData }).tables), normalizeEngineConfigDocument)
  const injected = injectCodePuppyConfig(userData, extPath, "dev", codepuppyBootstrap().paths.userConfig ?? null)
  unpublishTestBootstrap()
  expect(injected.ok).toBe(true)
  const engineConfig = JSON.parse(injected.config.content) as { plugins?: string[] }
  // ① alpha 自有 ext 确实进了引擎会读的那份配置(start() 的 config.content),且是唯一的插件;
  expect(engineConfig.plugins?.filter((entry) => !entry.startsWith("-"))).toEqual([extPath])
  // ② 而磁盘上的 `codepuppy.jsonc` 里没有它 —— main 只 seed 了一个 `{$schema}`,注入不写它。
  //    咽喉若误伤这条接缝,①会红;咽喉若其实拦不住磁盘写,②会红。
  expect(readFileSync(configPath(), "utf8")).not.toContain(extPath)
  expect(readFileSync(ledger.paths.engineConfig, "utf8")).not.toContain(extPath)
})
