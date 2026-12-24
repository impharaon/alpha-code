import { catalogFixture } from "../test-fixtures/catalog-v2/fixture"
// `#1594`(REQ-236 T18/T19):定制中心收成连接器 / 技能 / 助手三页 —— 每条 AC 一个具名判据。
//
// 独立进程运行:真实 Solid DOM 构建 + **真实** `useExtensions` + **真实** `ExtensionHub`(批准稿
// `docs/design/2026-10-30-req236-ux-config-pages/frame.html#hub`)。替身只有两处边界:SDK client
// (对面是引擎的 HTTP 服务)与 `window.api.ext`(对面是 main 进程);两者之内每一跳都是生产代码。
// 夹具形状取自生产类型:账本收据 = `preload/types.ts` `InstallReceipt`;三档状态 = `main/codepuppy-sidecar-messages.ts`
// `HubViewRow`;治理视图 = `main/ext-inventory.ts` `InventoryRow`;扩展包安全视图按 `main/package-installability.ts`
// `compatibleView` 的形状、以随包目录里 `package:github-official` 的真实呈现段与前置项 id 规则
// (`shared/package-secret-prerequisite.ts`:`<组件 id>#<变量名>`,label = 变量名)拼出。
//
// 「删掉该行为必须变红」的反向对照写在每条用例里:断言落在用户看得到 / 点得到的 DOM 上,
// 而不是「hub 调过某个函数」这类内部事实。

import { afterAll, expect, mock, test } from "bun:test"
import { transformAsync } from "@babel/core"
import presetTypescript from "@babel/preset-typescript"
import { GlobalRegistrator } from "@happy-dom/global-registrator"
import presetSolid from "babel-preset-solid"
import { hrefFor } from "../src/shared/route-manifest"
import { rendererCatalogFixture } from "../test-fixtures/catalog-v2/fixture"
const bundledCatalog = await rendererCatalogFixture()
import { DEFAULT_BUILTIN_POLICY } from "../src/main/codepuppy-builtin-policy"
import { evaluatePackageForHost, packageActionForReason } from "../src/main/package-installability"
import { decodeHubEntityRef, packageEntityDetail } from "../src/main/hub-entity-detail"
import type { CatalogPackageViewV1 } from "../src/shared/catalog-package-view"
import type { InstalledPackageV1 } from "../src/preload/types"
import { dict as zh } from "../src/renderer/i18n/zh"

GlobalRegistrator.register()
const solid = await import("solid-js/dist/solid.js")
mock.module("solid-js", () => solid)
const solidWeb = await import("solid-js/web/dist/web.js")
mock.module("solid-js/web", () => solidWeb)
// `solid-js/store` 少这一行**不报错**,而是静默失去反应性(判据在 CLAUDE.md《本机验证陷阱》)。
const solidStore = await import("solid-js/store/dist/store.js")
mock.module("solid-js/store", () => solidStore)

Bun.plugin({
  name: "hub-three-pages-solid-components",
  setup(builder) {
    builder.onLoad({ filter: /packages\/ui-mac\/src\/.*\.tsx$/ }, async (args) => {
      const transformed = await transformAsync(await Bun.file(args.path).text(), {
        filename: args.path,
        presets: [
          [presetSolid, { generate: "dom", hydratable: false }],
          [presetTypescript, { allExtensions: true, isTSX: true, onlyRemoveTypeImports: true }],
        ],
        sourceMaps: "inline",
      })
      return { contents: transformed?.code ?? "", loader: "js" }
    })
  },
})

// ── 边界替身(用例可驱动)───────────────────────────────────────────────────────────────────
type Receipt = { id: string; name: string; type: string; scope: "global" | "project"; installedAt: string; origin: string; version?: string }
let receipts: Receipt[] = []
let projectReceipts: Receipt[] = []
let pathname = "/"
let removalPending: Promise<void> | undefined
let inventoryRows: unknown[] = []
let hubRows: unknown[] = []
let hubWarnings: string[] = []
let inventoryError: { code: "integrity"; message: string } | undefined
let installedPackages: InstalledPackageV1[] = []
let packageAuthorizationItems: unknown[] = []
const prerequisiteCancels: unknown[] = []
const oauthResets: unknown[] = []
let factorySkillIds: string[] = []
let mcpStates: Record<string, { status: string; error?: string }> = {}
let authOutcome = "connected"
let authPending: Promise<void> | undefined
const hubListeners = new Set<() => void>()
/** #1994:main 的唯一投影;undefined = 本宿主没有 extensions 面(旧推导)。 */
let projections: unknown[] | undefined
/** #2000 item 21:main 状态投影每次被读时带的目录(不带 = main 落到默认目录,并为它读引擎)。 */
const statusQueries: Array<string | undefined> = []
/** #1994 §4.3.4:本机其他工具里的候选(undefined = 本宿主没有导入面)。 */
let externalCandidates: { candidateId: string; source: "claude" | "codex"; name: string; componentCount: number; alreadyInstalled: boolean }[] | undefined
const externalImports: unknown[] = []
const externalDiscovers: unknown[] = []
/** #1994 R1 #12:存密钥的调用与存完之后 main 的投影(undefined = 不变)。 */
const credentialSaves: unknown[] = []
let projectionsAfterSave: unknown[] | undefined
let secretFailure: string | undefined
/** #2000 UX-03:main 的凭据写口这一次失败(码同 `PackageActionResult`)。 */
let credentialFailure: "io" | "invalid_input" | undefined
let stateFailure: string | undefined
let leaveApplying = false
let remoteCatalog: unknown = { source: "none" }
const reconnects: unknown[] = []
let installPending: Promise<void> | undefined
let reconnectPending: Promise<void> | undefined
let reconnectOk = true
/** C2 / AC-12:main 从同一次收敛取回的本次结果(undefined = main 没带)。 */
let reconnectAttempts: unknown[] | undefined
/** AC-12:已安装扩展包清单这一次读多久(undefined = 立即读到)。 */
let installedPackagesPending: Promise<void> | undefined
/** 内置治理:main 要求先确认的助手(生产里是 build)。 */
let builtinConfirm: string[] = []
// D6 片 6b:本机文件条目走 main 的真实实现(createNativeSources + 临时账本),只替换引擎列表、项目同意与重载出口。
type NativeMain = ReturnType<(typeof import("../src/main/native-sources"))["createNativeSources"]>
let nativeMain: NativeMain | undefined
/** 技能 / 助手详情读的包账本行(main 的 `packageEntityDetail` 照生产形状读它)。 */
let entityRows: unknown[] = []
const calls = {
  importSkillFolder: 0,
  filePicker: [] as Array<{ title?: string }>,
  installCatalog: [] as Array<Record<string, unknown>>,
  setInstallState: [] as Array<Record<string, unknown>>,
  uninstall: [] as Array<Record<string, unknown>>,
  builtinApply: [] as unknown[],
  builtinConfirmed: [] as boolean[],
  builtinReset: 0,
  installPackage: [] as string[],
  packageState: [] as Array<{ packageId: string; state: string }>,
  packageSecrets: [] as Array<{ packageId: string; secrets: Record<string, string> }>,
  packageRemove: [] as string[],
  reloadRequest: [] as unknown[],
  auth: [] as string[],
  links: [] as string[],
  trustCheck: [] as string[],
  entityDetail: [] as unknown[],
}

// 引擎(对面是引擎的 HTTP 服务):真原生客户端经 `fakeEngine` 的 `fetch` 打到内存路由 —— MCP 列表按引擎真实形状
// (`McpServer`:`{ name, status }`,失败带 `[codepuppy:<码>]` 前缀,由生产的 `mcpStatus` 读回)、助手列表(`AgentInfo`)。
// 登录走窗口那份登录登记(`ServerInfo.auth`,生产由外壳给),替身只在那一跳。
const agentInfo = (id: string, mode: "primary" | "subagent", description?: string) => ({
  id, name: id, mode, hidden: false, request: { settings: {} }, permissions: [], ...(description ? { description } : {}),
})
const { fakeEngine } = await import("./fake-engine.fixture")
const { serverInfoFor } = await import("./server-info.fixture")
// 对话列表照引擎真实形状按 `directory` 过滤(SessionTable.directory)、按最后更新时间从新到旧;某段对话的消息可以先挂住
// (`messageGates`),看离开页签后还读不读。
const messageGates: Record<string, Promise<void>> = {}
const engine = fakeEngine([
  ["GET", /^\/api\/session$/, (call) => {
    const directory = call.query.get("directory")
    const sessions = engine.state.sessions as { location?: { directory?: string }; time?: { updated?: number } }[]
    return Response.json({ data: sessions.filter((item) => !directory || item.location?.directory === directory).sort((a, b) => (b.time?.updated ?? 0) - (a.time?.updated ?? 0)), cursor: {} })
  }],
  ["GET", /^\/api\/session\/([^/]+)\/message$/, async (_, m) => {
    await messageGates[m[1]!]
    return Response.json({ data: [...(engine.state.messages[m[1]!] ?? [])].reverse(), cursor: {} })
  }],
  ["GET", /^\/api\/mcp$/, () => Response.json({ data: Object.entries(mcpStates).map(([name, status]) => ({ name, status })) })],
  ["GET", /^\/api\/agent$/, () => Response.json({ data: [agentInfo("build", "primary"), agentInfo("codepuppy-ask", "primary"), { ...agentInfo("docs-writer", "subagent", "写文档:报告、规范、设计说明。"), permissions: [{ action: "edit", resource: "*", effect: "ask" }] }] })],
  ["POST", /^\/api\/experimental\/mcp\/[^/]+\/(connect|disconnect)$/, () => new Response(null, { status: 204 })],
])
const windowAuth = {
  mcp: {
    authenticate: async (_directory: string | undefined, name: string) => {
      calls.auth.push(name)
      await authPending
      if (authOutcome === "disabled") packageAuthorizationItems = packageAuthorizationItems.map((item) => ({ ...item as object, authenticated: true }))
      return { status: authOutcome } as never
    },
  },
}
type AuthStateForCase = { status: "logged-in" | "logged-out"; mode: "platform" | "byok"; platformStatus: "ready" | "recovering" }
const LOGGED_OUT: AuthStateForCase = { status: "logged-out", mode: "byok", platformStatus: "ready" }
/** `#1897` H2:云卡的灰显跟着登录态走;各用例在 mount 之前改它,`reset()` 还原为未登录。 */
let authStateForCase: AuthStateForCase = LOGGED_OUT
mock.module("../src/renderer/auth-recovery", () => ({
  subscribeAuthState: (listener: (state: AuthStateForCase) => void) => {
    listener(authStateForCase)
    return () => {}
  },
}))
mock.module("@solidjs/router", () => ({ useLocation: () => ({ get pathname() { return pathname } }) }))
mock.module("../src/renderer/codepuppy-ui/providers", () => ({ useContractHealth: () => () => null }))

Object.defineProperty(window, "api", {
  configurable: true,
  value: {
    get extensions() {
      if (projections === undefined && externalCandidates === undefined) return undefined
      return {
        // main 的读面:不带文件夹只回所有项目那一份;带文件夹连同这个文件夹的那一份一起回。
        status: async (query?: { id?: string; directory?: string }) => (statusQueries.push(query?.directory), projections ?? []).filter((item) => {
          const row = item as { packageId: string; scopeKey: string }
          return (!query?.id || row.packageId === query.id) && (row.scopeKey === "" || !!query?.directory)
        }),
        onStatusChanged: () => () => {},
        saveCredentials: async (input: { packageId: string; scopeKey: string }) => {
          credentialSaves.push(input)
          if (credentialFailure) return { ok: false as const, code: credentialFailure }
          if (projectionsAfterSave) projections = projectionsAfterSave
          const status = (projections ?? []).find((item) => (item as { packageId: string }).packageId === input.packageId)
          return { ok: true as const, status }
        },
        cancelPrerequisite: async (input: unknown) => { prerequisiteCancels.push(input); return { ok: false as const, code: "not_found" as const } },
        resetOAuthClient: async (input: { packageId: string; scopeKey: string; componentId?: string }) => {
          oauthResets.push(input)
          projections = projections?.map(item => { const value = item as { packageId: string; components: { componentId: string }[] }; return value.packageId === input.packageId ? { ...value, components: value.components.map(component => component.componentId === input.componentId ? { ...component, auth: { kind: "needs_auth" }, connection: { kind: "not_applicable" } } : component) } : value })
          return { ok: true as const, status: projections?.[0] }
        },
        // #2000:重连 —— 用例自己决定什么时候落定(reconnectPending)。
        reconnect: async (input: unknown) => {
          reconnects.push(input)
          await reconnectPending
          return reconnectOk ? { ok: true as const, ...(reconnectAttempts ? { attempts: reconnectAttempts } : {}) } : { ok: false as const, code: "not_found" as const }
        },
        discoverExternalCandidates: async (input: { source: "claude" | "codex" }) => {
          externalDiscovers.push(input)
          return (externalCandidates ?? []).filter((item) => item.source === input.source)
        },
        importSelectedCandidates: async (input: { candidateIds: string[] }) => {
          externalImports.push(input)
          return { ok: true as const, packageIds: input.candidateIds.map((id) => `package:${id}`), revision: 1 }
        },
      }
    },
    openFilePicker: async (options: { title?: string }) => {
      calls.filePicker.push(options)
      return null
    },
    openLink: async (url: string) => { calls.links.push(url) },
    updater: { check: async () => {} },
    // 本机连接器的管理页带现有「权限」段;这里只要它读得到「暂时读不到」,不测策略编辑本身。
    toolPolicy: { inventory: async () => ({ ok: false as const, reason: "fixture" }) },
    auth: { start: async () => {}, setMode: async () => {} },
    ext: {
      hostCode: { view: async () => ({ ok: true as const, value: [] }) },
      listInstalls: async () => ({ global: receipts, project: projectReceipts, warnings: [] }),
      sessionGrants: async () => ({ grants: [] }),
      factorySkillIds: async () => factorySkillIds,
      onSessionGrantsEnded: () => () => {},
      inventoryView: async () => ({ catalogVersion: null, catalogChannel: null, rows: inventoryRows, warnings: [], ...(inventoryError ? { error: inventoryError } : {}) }),
      installedPackages: async () => { await installedPackagesPending; return { ok: true as const, packages: installedPackages } },
      nativeSources: async (projectDir?: string) => (nativeMain ? { ok: true as const, rows: await nativeMain.rows(projectDir) } : { ok: true as const, rows: [] }),
      setNativeSourceState: async (intent: unknown) => (nativeMain ? nativeMain.setState(intent) : { ok: false as const, reason: "no native main" }),
      packageAuthorization: async (packageId: string) => ({ ok: true, packageId, items: packageAuthorizationItems }),
      // §4.5 / R8:管理页的能力视图读包账本;本夹具的「账本」就是 installedPackages(组件名 = 账本 hostName)。
      installedCapabilities: async (packageId: string, scope: "global" | { project: string }) => {
        const pack = installedPackages.find((entry) => entry.packageId === packageId)
        return pack ? { packageId, scope, presentation: { displayName: pack.displayName ?? pack.rootComponentName, version: pack.version ?? "" },
          components: pack.components.flatMap((component) => component.kind === "bundle" ? [] : [{ componentId: component.componentId, kind: component.kind, name: component.name }]), cloudEntries: [], secretNeeds: [] } : null
      },
      packageDetail: async (catalogId: string) => (remoteCatalog as { catalog?: { packages?: CatalogPackageViewV1[] } } | undefined)?.catalog?.packages?.find((view) => view.catalogId === catalogId) ?? null,
      installPackage: async (id: string) => { calls.installPackage.push(id); await installPending; return { ok: true } },
      setPackageState: async (intent: { packageId: string; state: "enabled" | "disabled" }) => {
        calls.packageState.push(intent)
        if (stateFailure) return { ok: false, reason: stateFailure }
        installedPackages = installedPackages.map((pack) => pack.packageId === intent.packageId ? { ...pack, desiredState: intent.state, components: pack.components.map((component) => ({ ...component, desiredState: intent.state })) } : pack)
        const pack = installedPackages.find((entry) => entry.packageId === intent.packageId)!
        hubRows = pack.components.map((component) => hubRow(component.componentId, component.name, component.kind, leaveApplying ? "reload-pending" : intent.state === "disabled" ? "installed" : "available", leaveApplying ? "reload-waiting" : undefined))
        hubRows.push(hubRow(pack.packageId, pack.rootComponentName, "package", leaveApplying ? "reload-pending" : intent.state === "disabled" ? "installed" : "available", leaveApplying ? "reload-waiting" : undefined))
        if (!leaveApplying) for (const component of pack.components.filter((entry) => entry.kind === "mcp")) mcpStates[component.name] = { status: intent.state === "disabled" ? "disabled" : "connected" }
        return { ok: true }
      },
      savePackageSecrets: async (intent: { packageId: string; secrets: Record<string, string> }) => { calls.packageSecrets.push(intent); if (secretFailure) return { ok: false, reason: secretFailure }; packageAuthorizationItems = packageAuthorizationItems.map((item) => ({ ...item as object, saved: true })); return { ok: true } },
      uninstallPackage: async (packageId: string) => { calls.packageRemove.push(packageId); await removalPending; installedPackages = installedPackages.filter((pack) => pack.packageId !== packageId); receipts = []; hubRows = []; mcpStates = {}; return { ok: true, packageId, removed: [], retained: [] } },
      advisoryActive: async () => ({ ids: [], fresh: true }),
      remoteCatalog: async () => remoteCatalog,
      checkRuntime: async () => ({ ok: true as const }),
      installCatalog: async (intent: Record<string, unknown>) => {
        calls.installCatalog.push(intent)
        return { ok: false as const, reason: "fixture: install not exercised here" }
      },
      setInstallState: async (intent: Record<string, unknown>) => {
        calls.setInstallState.push(intent)
        return { ok: true as const }
      },
      uninstallV2: async (intent: Record<string, unknown>) => {
        calls.uninstall.push(intent)
        return { ok: true as const }
      },
      preparePluginSource: async () => {
        calls.importSkillFolder++
        return { ok: false as const, canceled: true, detail: "canceled" }
      },
      hubView: async () => ({ directory: "/", rows: hubRows, warnings: hubWarnings }),
      // 项目同意:与打开项目时同一个确认,main 记下这一项目的决定(这里直接答「允许了」)。
      trustCheck: async (directory: string, origin?: string) => { calls.trustCheck.push(`${directory}#${origin}`); return { prompted: true, granted: true } },
      // 技能 / 助手详情:生产的 main 读法(严格解码 + 包账本条目),这里只替换账本那一跳。
      entityDetail: async (ref: unknown) => {
        calls.entityDetail.push(ref)
        const decoded = decodeHubEntityRef(ref)
        return decoded?.source === "package" ? packageEntityDetail(decoded, entityRows as never) : { ok: false as const, reason: "not-found" as const }
      },
      reloadRequest: async (input: unknown) => { calls.reloadRequest.push(input); return { ok: true as const, generation: 1 } },
      onSourcesSearchProgress: () => () => {},
      onHubViewChanged: (listener: () => void) => { hubListeners.add(listener); return () => { hubListeners.delete(listener) } },
      builtinRead: async () => ({
        gov: structuredClone(DEFAULT_BUILTIN_POLICY),
        protection: { hard: [], codepuppyInjected: [], confirm: builtinConfirm },
      }),
      builtinApply: async (next: unknown, _visible: unknown, confirmBuild?: boolean) => {
        calls.builtinApply.push(next)
        calls.builtinConfirmed.push(!!confirmBuild)
        return { ok: true as const }
      },
      builtinReset: async () => {
        calls.builtinReset++
        return { ok: true as const }
      },
      curationBlob: async () => undefined,
    },
  },
})

const { createComponent, createEffect, createRoot, createSignal } = solid
const { render } = solidWeb
// 必须**动态** import:静态 import 会在 registrator 之前牵出 solid-js。
const { ExtensionHub } = await import("../src/renderer/extensions/extension-hub")
const { openExtHubAt, openPackageManagement, extHubOpen, hubSection, setExtHubOpen, setHubSection, takeHubLocateTarget } = await import("../src/renderer/extensions/ext-hub-state")
// [#1908] 主区页签只在侧栏收起时出现(展开时由左栏分类切换);本文件的用例默认在收起态里点页签。
const { setSidebarCollapsed } = await import("../src/renderer/sidebar/sidebar-state")

const disposals: Array<() => void> = []
const flush = () => new Promise((resolve) => setTimeout(resolve, 0))
/** #2000 item 21 (K2):窗口正在看的目录(生产里由窗口给:会话 / 草稿的目录,首页是首页所在的目录;定制中心的引擎读取只用它)。
 *  这里照路由给:有目录的路由用那个目录,首页用 HOME_FOLDER。 */
const HOME_FOLDER = "/Users/tester/Alpha"
const { parseRoute } = await import("../src/shared/route-manifest")
const { settingsDirectoryOf } = await import("../src/renderer/codepuppy-ui/settings-directory")
const windowFolder = () => settingsDirectoryOf(parseRoute(pathname), () => undefined) ?? HOME_FOLDER
async function waitFor(assertion: () => void) {
  let failure: unknown
  for (let attempt = 0; attempt < 120; attempt++) {
    try {
      assertion()
      return
    } catch (error) {
      failure = error
      await flush()
    }
  }
  throw failure
}

test("catalog package owns one whole-package row (扩展包 channel, switch in its menu); 技能 lists its skills one card each (0.3.7 r2)", async () => {
  reset()
  const { hubPackageFixture } = await import("./hub-package.fixture")
  const sample = hubPackageFixture()
  installedPackages = sample.packages.map((entry) => ({
    packageId: entry.id,
    installedGraphDigest: "sha256:" + "a".repeat(64),
    displayName: entry.presentation!.displayName!,
    rootComponentName: entry.entries[0]!.sourceName,
    version: entry.version ?? null,
    origin: "catalog",
    desiredState: "enabled",
    components: entry.entries.map((component) => ({
      componentId: component.id, kind: component.kind as InstalledPackageV1["components"][number]["kind"],
      name: component.sourceName, required: true, desiredState: "enabled" as const,
    })),
  }))
  receipts = installedPackages.flatMap((pack) => pack.components.map((component) => receipt(component.componentId, component.name, component.kind)))
  pathname = hrefFor.directory("/tmp/hub-project-control")
  projectReceipts = [{ ...receipt("skill:supabase", "supabase", "skill"), scope: "project" }]
  // A separate project-independent skill is a control: package filtering must not swallow it.
  receipts.push(receipt("skill:safe-refactor", "safe-refactor", "skill"))
  mount("skills")
  // 0.3.7 r2:技能频道列包里的每个技能(一张卡一个技能,写明来自哪个包),整包卡只在「扩展包」频道。
  await waitFor(() => expect(qa('[data-group="installed"] [data-entity-package="package:supabase"]').map((card) => card.getAttribute("data-entity-name"))).toEqual(["supabase-postgres-best-practices", "supabase"]))
  for (const card of qa('[data-entity-package="package:supabase"]')) expect(q(".ui-badge.src", card)?.textContent).toBe("来自 supabase")
  expect(q('[data-installed-package="package:supabase"]')).toBeNull()
  expect(qa('[data-installed-row="skill:supabase"]')).toHaveLength(1)
  expect(q('[data-installed-row="skill:supabase-postgres-best-practices"]')).toBeNull()
  expect(q('[data-installed-row="skill:safe-refactor"]')).toBeInstanceOf(HTMLElement)
  // 项目里的与全局的同在「已安装」一组,靠来源标签区分。
  expect(q('[data-group="installed"] [data-installed-row="skill:supabase"]')?.textContent).toContain("supabase")
  expect(q('[data-group="installed"] [data-installed-row="skill:supabase"] .ui-badge.src')?.textContent).toBe("当前项目")
  setHubSection("packages")
  await waitFor(() => expect(q('[data-installed-package="package:supabase"]')).toBeInstanceOf(HTMLElement))
  const row = q('[data-installed-package="package:supabase"]')!
  expect(qa("button", row).map((button) => button.getAttribute("data-more") ?? "")).toEqual(["package:package:supabase"])
  click(q("[data-more]", row))
  await waitFor(() => expect(q('[role="switch"]')).toBeInstanceOf(HTMLElement))
  expect(document.body.textContent).toContain("管理")
  expect(document.body.textContent).toContain("移除")
})

test("package plus installs directly before separate credentials without an installation wall", async () => {
  reset()
  calls.installPackage.length = 0
  const { hubPackageFixture } = await import("./hub-package.fixture")
  const sample = hubPackageFixture()
  const view = await evaluatePackageForHost(sample.packages[0])
  remoteCatalog = { source: "remote", catalog: { version: "hub-real", entries: bundledCatalog.entries, packages: [view] } }
  mount()
  await waitFor(() => expect(q('[data-package-card="package:github"]')).toBeInstanceOf(HTMLElement))
  const card = q('[data-package-card="package:github"]')!
  expect(qa("button", card).map((button) => [button.hasAttribute("data-iact"), button.getAttribute("aria-label")?.startsWith("安装")])).toEqual([[true, true]])
  expect(q("button svg", card)).toBeInstanceOf(SVGElement)
  click(q("button", card))
  await waitFor(() => expect(calls.installPackage).toEqual(["package:github"]))
  expect(document.body.textContent).not.toContain("确认安装")
  expect(document.body.textContent).not.toContain("未经审核，装好后默认关闭")
  expect(document.body.textContent).not.toContain("codepuppy.secret-prerequisite.v1")
})

test("installed package management keeps token entry available after closing its window", async () => {
  reset()
  const { hubPackageFixture } = await import("./hub-package.fixture")
  const entry = hubPackageFixture().packages[0]!
  installedPackages = [{
    packageId: entry.id, installedGraphDigest: "sha256:" + "b".repeat(64),
    displayName: entry.presentation!.displayName!, rootComponentName: "github", version: entry.version ?? null,
    origin: "catalog", desiredState: "disabled",
    components: [{ componentId: entry.entries[0]!.id, kind: "mcp", name: "github", required: true, desiredState: "disabled" }],
  }]
  packageAuthorizationItems = [{ kind: "secret", componentId: entry.entries[0]!.id, prerequisiteId: "GITHUB_PERSONAL_ACCESS_TOKEN", serviceName: "github", label: "GITHUB_PERSONAL_ACCESS_TOKEN", saved: false }]
  receipts = [receipt(entry.entries[0]!.id, "github", "mcp")]
  mount()
  await waitFor(() => expect(q('[data-installed-package="package:github"]')).toBeInstanceOf(HTMLElement))
  click(q('[data-installed-package="package:github"] [data-more]'))
  await waitFor(() => expect(q('[data-menu-item="manage"]')).toBeInstanceOf(HTMLElement))
  click(q('[data-menu-item="manage"]'))
  await openSettingsTab()
  expect(q(".ui-entity .meta")?.textContent).toContain("生效范围")
  const openToken = () => click(q(".codepuppy-ext-detail [data-package-secret]"))
  // 账户段在读到账户项之后才画。
  await waitFor(() => expect(q(".codepuppy-ext-detail [data-package-secret]")).toBeInstanceOf(HTMLElement))
  openToken()
  await waitFor(() => expect(q('[data-stage-api-key] input[type="password"]')).toBeInstanceOf(HTMLInputElement))
  expect(q(".ui-dialog")?.textContent).not.toContain("GITHUB_PERSONAL_ACCESS_TOKEN")
  click(q('.ui-dialog .ui-dialog-h button[aria-label="关闭"]'))
  await waitFor(() => expect(q('[data-stage-api-key]')).toBeNull())
  openToken()
  await waitFor(() => expect(q('[data-stage-api-key] input[type="password"]')).toBeInstanceOf(HTMLInputElement))
})
const q = <T extends Element = HTMLElement>(selector: string, root: ParentNode = document) => root.querySelector<T>(selector)
const qa = (selector: string, root: ParentNode = document) => Array.from(root.querySelectorAll<HTMLElement>(selector))
function click(element: Element | null) {
  expect(element).toBeInstanceOf(HTMLElement)
  ;(element as HTMLElement).click()
}
/** 一个界面元素**整段**就是这句话(短标签用它判,不用子串 —— 「来源」「官方」也会出现在目录描述的正文里)。 */
const leavesSaying = (text: string, root: ParentNode = document) =>
  qa("*", root)
    .filter((node) => node.children.length === 0 && (node.textContent ?? "").trim() === text)
    .map((node) => node.outerHTML)
/** 断言「不在」时只把一小段 HTML 交给 expect —— 失败时 bun 会完整打印收到的值,而一个 DOM 节点的对象图大到能把进程拖死。 */
const html = (node: Element | null) => node?.outerHTML.slice(0, 300) ?? null
async function openMenu(trigger: Element | null) {
  click(trigger)
  await waitFor(() => expect(q("[data-menu]")).toBeInstanceOf(HTMLElement))
  return qa("[data-menu] [data-menu-item]").map((item) => item.getAttribute("data-menu-item"))
}

function mount(section: "connectors" | "skills" | "agents" | "packages" = "connectors") {
  setSidebarCollapsed(true)
  setHubSection(section)
  const root = document.createElement("div")
  root.id = "root"
  root.className = "a-ui"
  document.body.append(root)
  disposals.push(
    render(
      () => createComponent(ExtensionHub, { server: ((info) => () => info)(serverInfoFor({ baseUrl: "http://127.0.0.1:4096", fetch: engine.fetch, auth: windowAuth })), open: () => true, onClose: () => {}, directory: windowFolder }),
      root,
    ),
  )
}
/** #2000:main 的唯一投影(形状 = `ExtensionStatusProjectionV1`);行、左栏、详情只读它。 */
function statusOf(packageId: string, state: string, options: { operation?: string; components?: unknown[]; actions?: string[] } = {}) {
  return {
    v: 1, packageId, scopeKey: "", installed: true, enabled: state !== "disabled", revision: 1, observedAt: 0,
    operation: options.operation ? { kind: options.operation, operationId: "op_1", startedAt: 0 } : { kind: "idle" },
    readiness: { auth: { kind: "not_required" }, connection: { kind: "not_applicable" }, loaded: "loaded" },
    components: options.components ?? [], observation: "current", display: { state, actions: options.actions ?? [] },
  }
}
const refreshHub = () => { for (const listener of hubListeners) listener() }
function reset() {
  projections = undefined
  statusQueries.splice(0)
  externalCandidates = undefined
  externalImports.splice(0)
  externalDiscovers.splice(0)
  credentialSaves.splice(0)
  projectionsAfterSave = undefined
  setSidebarCollapsed(true)
  authStateForCase = LOGGED_OUT
  secretFailure = undefined
  credentialFailure = undefined
  projectReceipts = []
  pathname = "/"
  removalPending = undefined
  for (const dispose of disposals.splice(0)) dispose()
  document.body.replaceChildren()
  receipts = []
  inventoryRows = []
  hubRows = []
  hubWarnings = []
  inventoryError = undefined
  installedPackages = []
  factorySkillIds = []
  packageAuthorizationItems = []
  prerequisiteCancels.splice(0)
  oauthResets.splice(0)
  mcpStates = {}
  authOutcome = "connected"
  authPending = undefined
  stateFailure = undefined
  reconnects.splice(0)
  reconnectPending = undefined
  reconnectOk = true
  reconnectAttempts = undefined
  installedPackagesPending = undefined
  builtinConfirm = []
  calls.builtinReset = 0
  installPending = undefined
  leaveApplying = false
  calls.importSkillFolder = 0
  nativeMain = undefined
  entityRows = []
  for (const list of [calls.filePicker, calls.installCatalog, calls.setInstallState, calls.uninstall, calls.builtinApply, calls.builtinConfirmed, calls.installPackage, calls.packageState, calls.packageSecrets, calls.packageRemove, calls.reloadRequest, calls.auth, calls.links, calls.trustCheck, calls.entityDetail]) list.length = 0
}
afterAll(async () => {
  reset()
  await GlobalRegistrator.unregister()
})

const receipt = (id: string, name: string, type: string): Receipt => ({
  id,
  name,
  type,
  scope: "global",
  installedAt: "2026-10-30T00:00:00.000Z",
  origin: "catalog",
  version: (bundledCatalog as { version: string }).version,
})
const inventoryRow = (id: string, name: string, kind: string, activation: "enabled" | "disabled") => ({
  id,
  name,
  kind,
  scope: "global",
  activation,
  health: { state: "healthy", issues: [] },
})
const hubRow = (id: string, name: string, kind: string, state: string, code?: string) => ({
  id,
  scope: "global",
  name,
  kind,
  displayName: name,
  description: "",
  installed: true,
  enabled: true,
  state,
  ...(code ? { stateReason: { code } } : {}),
  authorization: "none",
})

// ═══════════════════════════════════════════════════════════════════════════════════════

test("AC1 定制中心顶层是「连接器」「技能」「助手」「扩展包」四个页签,点哪页显示哪页", async () => {
  reset()
  mount()
  // #2000(样张 #shell-hub):第四类「扩展包」。
  await waitFor(() => expect(qa(".codepuppy-ext-tab").length).toBe(4))
  expect(qa(".codepuppy-ext-tab").map((tab) => tab.textContent)).toEqual([
    zh["codepuppy.ext.tabConnectors"],
    zh["codepuppy.ext.tabSkills"],
    zh["codepuppy.ext.tabAgents"],
    zh["codepuppy.ext.tabPackages"],
  ])
  // 原推荐 / 插件 / 套件 / 已安装 / 导入 / 云能力不再是页签。
  for (const gone of ["codepuppy.ext.tabFeatured", "codepuppy.ext.tabPlugins", "codepuppy.ext.tabBundles", "codepuppy.ext.tabInstalled", "codepuppy.ext.tabCreate", "codepuppy.ext.tabCloud"] as const)
    expect(qa(".codepuppy-ext-tab").map((tab) => tab.textContent)).not.toContain(zh[gone])
  for (const [key, title] of [
    ["skills", zh["codepuppy.ext.tabSkills"]],
    ["agents", zh["codepuppy.ext.tabAgents"]],
    ["connectors", zh["codepuppy.ext.tabConnectors"]],
  ] as const) {
    click(q(`[data-tab="${key}"]`))
    await waitFor(() => expect(q(".codepuppy-ext-tab[data-active]")?.textContent).toBe(title))
    expect(q(`[data-tab="${key}"]`)?.hasAttribute("data-active")).toBe(true)
  }
  // 原页签的去处(批准稿「页签方案」表):套件与云能力是连接器页的两组。
  await waitFor(() => expect(q("[data-group='bundles']")).toBeInstanceOf(HTMLElement))
  expect(q("[data-group='cloud']")).toBeInstanceOf(HTMLElement)
})

test("AC2 / 0.3.7 r2 每页只有标题、搜索框、「添加 ▾」与「检查更新」:标题下没有说明副标题,没有「推荐 / 系统」分段;来源 / 许可证筛选、说明框、页脚说明与「尚未完成审核分级」整段都不再渲染", async () => {
  reset()
  mount()
  for (const [key, placeholder] of [
    ["connectors", "codepuppy.ext.searchConnectors"],
    ["skills", "codepuppy.ext.searchSkills"],
    ["agents", "codepuppy.ext.searchAgents"],
    ["packages", "codepuppy.ext.searchPackages"],
  ] as const) {
    click(q(`[data-tab="${key}"]`))
    await waitFor(() => expect(q<HTMLInputElement>(".codepuppy-ext-pagehd input[type='search']")?.placeholder).toBe(zh[placeholder]))
    const head = q(".codepuppy-ext-pagehd")!
    expect(q("[data-more='add']", head)?.textContent).toBe(zh["codepuppy.ext.add"])
    // 标题下面直接是分组:没有说明副标题,也没有游离的「推荐」「系统」分段条。
    expect(html(q(".codepuppy-ext-ph-desc"))).toBeNull()
    expect(html(q("[data-segment]"))).toBeNull()
    for (const sub of ["codepuppy.ext.connectorsSub", "codepuppy.ext.skillsSub", "codepuppy.ext.agentsSub", "codepuppy.ext.packagesSub"] as const)
      expect(document.body.textContent, `${key} 还在渲染 ${sub}`).not.toContain(zh[sub])
    await flush()
    expect(html(q(".codepuppy-ext-filters, .codepuppy-ext-fchip, .codepuppy-ext-callout, .codepuppy-ext-group-note, .codepuppy-ext-hero"))).toBeNull()
    // 筛选条与「未分级」组头是短标签:判「没有哪个元素整段就是它」。
    for (const gone of ["codepuppy.ext.filterSource", "codepuppy.ext.filterLicense", "codepuppy.ext.filterAll", "codepuppy.ext.ungradedGroup", "codepuppy.ext.tabFeatured", "codepuppy.ext.segSystem"] as const)
      expect(leavesSaying(zh[gone]), `${key} 还在渲染 ${gone}`).toEqual([])
    // 说明框与页脚说明是整段话:判子串。
    const text = document.body.textContent ?? ""
    for (const gone of ["codepuppy.ext.ungradedNote", "codepuppy.ext.compatNote", "codepuppy.builtin.note", "codepuppy.ext.agentsNote", "codepuppy.ext.heroSub", "codepuppy.ext.pluginNote", "codepuppy.ext.createViaChatBody"] as const)
      expect(text, `${key} 还在渲染 ${gone}`).not.toContain(zh[gone])
  }
})

test("AC3 列表行 = 图标 + 名称 + 一行描述 + 一个动作,双列排布;行上不再挂来源、版本、兼容、就绪、运行位置标签", async () => {
  reset()
  mount()
  await waitFor(() => expect(qa("[data-group] > .codepuppy-ext-kit").length).toBeGreaterThan(10))
  for (const key of ["connectors", "skills", "agents"] as const) {
    click(q(`[data-tab="${key}"]`))
    await waitFor(() => expect(qa(".codepuppy-ext-grid > .codepuppy-ext-kit").length).toBeGreaterThan(0))
    for (const row of qa(".codepuppy-ext-grid > .codepuppy-ext-kit")) {
      // 每一行都住在双列网格里(`.codepuppy-ext-grid` = 两列,窄于 620px 时一列)。
      expect(row.parentElement?.classList.contains("codepuppy-ext-grid")).toBe(true)
      expect(q(":scope > .codepuppy-ext-kit-ic", row)).toBeInstanceOf(HTMLElement)
      expect(q(":scope > .codepuppy-ext-kit-body > .codepuppy-ext-kit-ttl > b", row)?.textContent?.length).toBeGreaterThan(0)
      expect(q(":scope > .codepuppy-ext-kit-body > .codepuppy-ext-kit-desc", row)).toBeInstanceOf(HTMLElement)
      // 恰好一个动作:一颗按钮,或一个「…」(0.3.7 r2:放在定宽 72 的动作位里)。
      expect(qa(":scope > button, :scope > .codepuppy-ext-more, :scope > .codepuppy-ext-kit-act > button, :scope > .codepuppy-ext-kit-act > .codepuppy-ext-more", row).length, row.textContent ?? "").toBe(1)
      expect(html(q(".codepuppy-ext-chip, .codepuppy-ext-meta, .codepuppy-ext-type-pill, .codepuppy-ext-ver, .codepuppy-ext-package-state, .codepuppy-ext-verify-chip", row))).toBeNull()
    }
    for (const gone of ["codepuppy.ext.sourceOfficial", "codepuppy.ext.sourceCommunity", "codepuppy.ext.sourceCodePuppy", "codepuppy.ext.packageVerdictCompatible", "codepuppy.ext.packagePrerequisiteReady", "codepuppy.ext.metaCloudExec", "codepuppy.ext.packageSourceRemote", "codepuppy.ext.packageSourceBuiltin", "codepuppy.ext.metaRestart", "codepuppy.ext.factoryBuiltin"] as const)
      for (const row of qa(".codepuppy-ext-grid > .codepuppy-ext-kit:not([data-factory-skill])"))
        expect(leavesSaying(zh[gone], row), `${key} 行上还有 ${gone}`).toEqual([])
  }
})

test("AC4 / 0.3.7 r2 「添加 ▾」跟着当前频道:连接器 = 自定义连接器 / 文件夹 / Git / 本机其他工具,技能 = 文件夹 / Git,助手 = 助手文件 / Git;各自打开原来那个导入窗口", async () => {
  reset()
  mount("connectors")
  const items = await openMenu(q("[data-more='add']"))
  expect(items).toEqual(["custom-connector", "folder", "git", "external"])
  expect(qa("[data-menu] [data-menu-item]").map((item) => item.textContent)).toEqual([
    zh["codepuppy.ext.customMcp"],
    zh["codepuppy.ext.importFolder"],
    zh["codepuppy.ext.importGit"],
    "从本机其他工具导入",
  ])
  // 文件夹 → main 的目录选择 + 导入(与原「导入」页的文件夹卡同一个入口)。
  click(q("[data-menu-item='folder']"))
  await waitFor(() => expect(calls.importSkillFolder).toBe(1))
  expect(html(q("[data-menu]"))).toBeNull()
  // Git → 原来那个 Git 地址窗口。
  await openMenu(q("[data-more='add']"))
  click(q("[data-menu-item='git']"))
  await waitFor(() => expect(q("[role='dialog']")?.textContent).toContain(zh["codepuppy.ext.importGitTitle"]))
  click(qa("[role='dialog'] .a-dialog-footer .a-btn")[0]!)
  await waitFor(() => expect(html(q("[role='dialog']"))).toBeNull())
  // 自定义连接器 → 原来那个填写窗口。
  await openMenu(q("[data-more='add']"))
  click(q("[data-menu-item='custom-connector']"))
  await waitFor(() => expect(q("[role='dialog']")?.textContent).toContain(zh["codepuppy.ext.customMcpTitle"]))
  click(qa("[role='dialog'] .a-dialog-footer .a-btn")[0]!)
  await waitFor(() => expect(html(q("[role='dialog']"))).toBeNull())
  // 技能频道只有技能的来源。
  click(q("[data-tab='skills']"))
  await waitFor(() => expect(q<HTMLInputElement>(".codepuppy-ext-pagehd input[type='search']")?.placeholder).toBe(zh["codepuppy.ext.searchSkills"]))
  expect(await openMenu(q("[data-more='add']"))).toEqual(["folder", "git", "external"])
  click(q("[data-more='add']"))
  await waitFor(() => expect(html(q("[data-menu]"))).toBeNull())
  // 助手频道:导入助手 → 选 .md 文件(随后是原来那个映射预览窗口)。
  click(q("[data-tab='agents']"))
  await waitFor(() => expect(q<HTMLInputElement>(".codepuppy-ext-pagehd input[type='search']")?.placeholder).toBe(zh["codepuppy.ext.searchAgents"]))
  expect(await openMenu(q("[data-more='add']"))).toEqual(["agent", "git", "external"])
  click(q("[data-menu-item='agent']"))
  await waitFor(() => expect(calls.filePicker).toEqual([{ title: zh["codepuppy.ext.importAgentPick"], extensions: ["md"] } as never]))
})

// #1994 §4.3.4(样张 #hub-import):外部导入只在用户点「添加 ▾ → 从本机其他工具导入」时出现;打开时一项都不勾,
// 已安装的那行不能选,计数是项数与组件数,0 项时主按钮不可点;导入只交 main 给的候选编号。
test("#1994 从本机其他工具导入:抽屉打开时一项都不勾,已安装不可选,计数与导入所选只交候选编号", async () => {
  reset()
  externalCandidates = [
    { candidateId: "claude:github", source: "claude", name: "github", componentCount: 3, alreadyInstalled: true },
    { candidateId: "claude:linear", source: "claude", name: "linear", componentCount: 2, alreadyInstalled: false },
    { candidateId: "codex:figma", source: "codex", name: "figma", componentCount: 3, alreadyInstalled: false },
  ]
  mount("connectors")
  await flush()
  // 启动不读本机其他工具。
  expect(externalDiscovers).toEqual([])
  expect(q("[data-external-import]")).toBeNull()
  await openMenu(q("[data-more='add']"))
  click(q("[data-menu-item='external']"))
  await waitFor(() => expect(qa("[data-import-row]")).toHaveLength(3))
  expect(externalDiscovers.map((item) => (item as { source: string }).source).sort()).toEqual(["claude", "codex"])
  const count = () => q("[data-import-count]")?.textContent
  const submit = () => qa("[data-external-import-footer] button").find((node) => node.textContent?.includes("导入所选"))!
  expect(count()).toBe("已选 0 项 · 0 个组件")
  expect(submit().getAttribute("aria-disabled")).toBe("true")
  // 不可点时说为什么(UX-15):读屏与悬停读到同一句。
  expect(document.getElementById(submit().getAttribute("aria-describedby") ?? "")?.textContent).toBe("先勾选要导入的项")
  expect(qa("[data-import-pick] input").filter((input) => (input as HTMLInputElement).checked)).toHaveLength(0)
  // 已安装那一行的勾选框不能点。
  const installedPick = q("[data-import-pick='claude:github'] input") as HTMLInputElement
  expect(installedPick.disabled || installedPick.closest("[aria-disabled='true']") !== null || installedPick.getAttribute("aria-disabled") === "true").toBe(true)
  // 全选只勾可选的两行:2 项 · 5 个组件。
  click(q("[data-import-select-all] input"))
  await waitFor(() => expect(count()).toBe("已选 2 项 · 5 个组件"))
  click(submit())
  await waitFor(() => expect(externalImports).toHaveLength(1))
  expect(externalImports[0]).toEqual({ candidateIds: ["claude:linear", "codex:figma"], scope: { kind: "global" } })
  await waitFor(() => expect(q("[data-external-import]")).toBeNull())
})

test("AC5 / 0.3.7 r2 每页第一组是「已安装」:单独装的、应用自带的技能与内置命令、应用自带的助手都在这一组,带来源标签;已装行的「…」含停用 / 移除 / 设置,内置的隐藏 / 停用 / 自定义仍可用", async () => {
  reset()
  receipts = [receipt("skill:conventional-commits", "conventional-commits", "skill")]
  inventoryRows = [inventoryRow("skill:conventional-commits", "conventional-commits", "skill", "enabled")]
  factorySkillIds = ["skill-creator", "agent-creator", "cloud-capabilities"]
  mount("skills")
  await waitFor(() => expect(q("[data-group='installed'] [data-installed-row='skill:conventional-commits']")).toBeInstanceOf(HTMLElement))
  // 「已安装」是这一页的第一组,标题下面直接是它。
  expect(q(".codepuppy-ext-center .codepuppy-ext-grp .codepuppy-ext-grp-toggle")?.textContent).toContain(zh["codepuppy.ext.tabInstalled"])
  const row = q("[data-installed-row='skill:conventional-commits']")!
  expect(q(".ui-badge.src", row)?.textContent).toBe("本机全局")
  expect(await openMenu(q("[data-more]", row))).toEqual(["disable", "remove", "settings"])
  expect(qa("[data-menu] [data-menu-item]").map((item) => item.textContent)).toEqual([
    zh["codepuppy.ext.turnOff"],
    zh["codepuppy.ext.remove"],
    zh["codepuppy.ext.rowSetup"],
  ])
  click(q("[data-menu-item='disable']"))
  await waitFor(() => expect(calls.setInstallState).toEqual([expect.objectContaining({ name: "conventional-commits", state: "disabled" })]))
  await openMenu(q("[data-more]", row))
  click(q("[data-menu-item='remove']"))
  await waitFor(() => expect(calls.uninstall).toEqual([expect.objectContaining({ type: "skill", name: "conventional-commits" })]))
  // DESIGN-v033-core-reliability §4.4(#1919):停用与移除之后由 main 按账本差集决定要不要重载,渲染进程一次也不请求。
  await flush()
  expect(calls.reloadRequest).toEqual([])
  // 已装的不再在「推荐」里重复出现;出厂内置技能不在「推荐」里。
  expect(html(q("[data-entry='skill:conventional-commits']"))).toBeNull()
  expect(html(q("[data-entry='skill:skill-creator']"))).toBeNull()

  // 出厂内置技能与内置命令在「已安装」里,标「系统内置」;命令的「…」是「自定义」。
  await waitFor(() => expect(q("[data-group='installed'] [data-factory-skill='skill-creator']")).toBeInstanceOf(HTMLElement))
  // 应用自己起名的出厂技能显示中文名,id 只留在悬停提示里(技术详情才写 id)。
  await waitFor(() => expect(q("[data-factory-skill='agent-creator']")).toBeInstanceOf(HTMLElement))
  expect(q("[data-factory-skill='agent-creator'] b")!.textContent).toBe("助手创建助手")
  expect(q("[data-factory-skill='agent-creator'] b")!.getAttribute("title")).toBe("agent-creator")
  expect(q("[data-factory-skill='agent-creator'] .ui-badge.src")?.textContent).toBe("系统内置")
  expect(q("[data-factory-skill='cloud-capabilities'] b")!.textContent).toBe("云端能力")
  await waitFor(() => expect(qa("[data-group='installed'] [data-builtin-command]").map((n) => n.getAttribute("data-builtin-command"))).toEqual(["init", "review"]))
  expect(q("[data-builtin-command='init'] .ui-badge.src")?.textContent).toBe("系统内置")
  expect(await openMenu(q("[data-builtin-command='init'] [data-more]"))).toEqual(["override"])
  click(q("[data-menu-item='override']"))
  await waitFor(() => expect(q('.ui-dialog textarea')).toBeInstanceOf(HTMLElement))
  click(q('.ui-dialog [aria-label="关闭"]'))
  await waitFor(() => expect(q('.ui-dialog')).toBeNull())

  // 助手频道:应用自带的助手在「已安装」里标「系统内置」,「…」= 隐藏 / 停用 / 自定义 / 恢复默认设置,点下去真的写治理;
  // 没有名单模式条,内部档位助手(codepuppy-ask 等)不列。
  click(q("[data-tab='agents']"))
  await waitFor(() => expect(q("[data-group='installed'] [data-builtin-agent='build']")).toBeInstanceOf(HTMLElement))
  expect(q("[data-builtin-agent='build'] .ui-badge.src")?.textContent).toBe("系统内置")
  expect(html(q(".codepuppy-gov-bar"))).toBeNull()
  expect(html(q("[data-builtin-agent='codepuppy-ask']"))).toBeNull()
  expect(html(q("[data-own-agent='codepuppy-ask']"))).toBeNull()
  expect(await openMenu(q("[data-builtin-agent='build'] [data-more]"))).toEqual(["hide", "disable", "override", "reset"])
  click(q("[data-menu-item='hide']"))
  await waitFor(() => expect(calls.builtinApply.length).toBe(1))
  expect((calls.builtinApply[0] as { agents: { hide: string[] } }).agents.hide).toEqual(["build"])
  // 自己在对话里建的助手在同一组,标「本机全局」。
  expect(q("[data-group='installed'] [data-own-agent='docs-writer']")).toBeInstanceOf(HTMLElement)
  expect(q("[data-own-agent='docs-writer'] .ui-badge.src")?.textContent).toBe("本机全局")
})

test("AC6 需要令牌的扩展包仍可直接添加,安装与令牌填写分开", async () => {
  reset()
  const sample = catalogFixture().usable.find(item => item.manifest.id === "package:github-official")!.manifest
  const github: CatalogPackageViewV1 = {
    catalogId: sample.id,
    verdict: "compatible",
    action: packageActionForReason("package-prerequisite-required"),
    components: [{ componentId: "mcp:github-official", role: "root", required: true, included: true, skipReasonCode: null }],
    prerequisites: {
      status: "required-action",
      items: [{ prerequisiteId: "mcp:github-official#GITHUB_PERSONAL_ACCESS_TOKEN", label: "GITHUB_PERSONAL_ACCESS_TOKEN", required: true }],
    },
    presentation: { ...sample.presentation, displayName: sample.presentation?.displayName ?? sample.name, description: sample.description ?? "", version: sample.version! },
  }
  remoteCatalog = {
    source: "remote",
    catalog: { version: (bundledCatalog as { version: string }).version, entries: (bundledCatalog as { entries: unknown[] }).entries, packages: [github] },
  }
  mount("connectors")
  await waitFor(() => expect(q("[data-package-card='package:github-official']")).toBeInstanceOf(HTMLElement))
  const row = q("[data-package-card='package:github-official']")!
  expect(q(".codepuppy-ext-kit-desc", row)?.textContent).toBe(sample.description ?? "")
  expect(qa("button", row).map((button) => [button.hasAttribute("data-iact"), button.getAttribute("aria-label")?.startsWith("安装")])).toEqual([[true, true]])
  // #2000(样张 #hub-stage-install):卡上只有图标、名称、一行说明与一个动作;前提徽标在详情页。
  expect(qa("[data-prerequisite-badge]", row)).toEqual([])
  expect(document.body.textContent).not.toContain("需要先处理")
  expect(document.body.textContent).not.toContain("处理前置条件")
  // 「设置」= 原来的「处理前置条件」那一趟:同一条安装意图出站(随后由 main 的 authorize 臂打开填令牌的确认屏)。
  click(q("button", row))
  await waitFor(() => expect(calls.installPackage).toEqual(["package:github-official"]))
})

// 目录在线时只发扩展包(条目为空):每个包按组件种类放到对应页 —— 纯技能包在技能页(按目录分类成组),纯助手包在助手页,
// 带连接器的包在连接器页,混合包出现在它组件落到的每一页;已装的纯技能包也只在技能页。
test("catalog and installed packages show on the page of their component kinds; mixed packages only on 扩展包 (0.3.7 r2)", async () => {
  reset()
  const manifests = catalogFixture().usable.map((item) => item.manifest)
  const views = await Promise.all(["mcp:git", "skill:conventional-commits", "agent:bug-triage", "package:supabase"].map((id) => evaluatePackageForHost(manifests.find((manifest) => manifest.id === id)!)))
  const previousCatalog = remoteCatalog
  remoteCatalog = { source: "remote", catalog: { version: "hub-real", entries: [], packages: views } }
  // 已装包按生产形状:账本给非原生包合成的包根(kind bundle)排第一,其后是组件(main/packages-store/queries.ts、ext-ipc.ts)。
  const canvas = manifests.find((manifest) => manifest.id === "skill:canvas-design")!
  const canvasRoot = { componentId: canvas.id, kind: "bundle", name: `bundle--global--${canvas.id}`, required: true, desiredState: "enabled" as const }
  const canvasComponents = canvas.entries.map((component) => ({ componentId: component.id, kind: component.kind, name: component.sourceName, required: true, desiredState: "enabled" as const }))
  installedPackages = [{
    packageId: canvas.id, installedGraphDigest: "sha256:" + "c".repeat(64), displayName: canvas.presentation!.displayName!, rootComponentName: canvasRoot.name,
    version: canvas.version ?? null, origin: "catalog", desiredState: "enabled",
    components: [canvasRoot, ...canvasComponents],
  }]
  receipts = canvasComponents.map((component) => receipt(component.componentId, component.name, component.kind))
  const cards = () => qa("[data-package-card]").map((card) => card.getAttribute("data-package-card"))
  try {
    // 0.3.7 r2:连接器 / 技能 / 助手频道只推荐组件全落在这一页的包;混合包(supabase:技能 + 连接器)只在「扩展包」频道。
    mount("connectors")
    await waitFor(() => expect(cards()).toEqual(["mcp:git"]))
    expect(qa('[data-group="packages"] [data-package-card]').map((card) => card.getAttribute("data-package-card"))).toEqual(["mcp:git"])
    expect(q('[data-installed-package="skill:canvas-design"]')).toBeNull()

    click(q('[data-tab="skills"]'))
    await waitFor(() => expect(cards()).toEqual(["skill:conventional-commits"]))
    expect(q('[data-group-id="recommended"] .codepuppy-ext-grp-toggle')?.textContent).toContain("推荐技能")
    expect(q('[data-group="recommended"] [data-package-card="skill:conventional-commits"]')).toBeInstanceOf(HTMLElement)
    // 已装的纯技能包按技能成卡,技能频道没有整包卡。
    expect(q('[data-group="installed"] [data-entity-package="skill:canvas-design"]')).toBeInstanceOf(HTMLElement)
    expect(q('[data-installed-package="skill:canvas-design"]')).toBeNull()

    click(q('[data-tab="agents"]'))
    await waitFor(() => expect(cards()).toEqual(["agent:bug-triage"]))
    expect(q('[data-group="recommended"] [data-package-card="agent:bug-triage"]')).toBeInstanceOf(HTMLElement)
    expect(q('[data-installed-package="skill:canvas-design"]')).toBeNull()

    click(q('[data-tab="packages"]'))
    await waitFor(() => expect(cards()).toEqual(["mcp:git", "skill:conventional-commits", "agent:bug-triage", "package:supabase"]))
    expect(q('[data-group-id="recommended"] .codepuppy-ext-grp-toggle')?.textContent).toContain("推荐扩展包")
    expect(q('[data-group="installed"] [data-installed-package="skill:canvas-design"]')).toBeInstanceOf(HTMLElement)
  } finally {
    remoteCatalog = previousCatalog
  }
})

test("AC7 未完成审核的扩展装上默认关闭:行上「未开启」+「开启」;待生效的行「待生效 · …」+「立即生效」", async () => {
  reset()
  receipts = [receipt("mcp:fetch", "fetch", "mcp"), receipt("skill:mcp-builder", "mcp-builder", "skill"), receipt("skill:brand-guidelines", "brand-guidelines", "skill")]
  inventoryRows = [
    inventoryRow("mcp:fetch", "fetch", "mcp", "disabled"),
    inventoryRow("skill:mcp-builder", "mcp-builder", "skill", "enabled"),
    inventoryRow("skill:brand-guidelines", "brand-guidelines", "skill", "enabled"),
  ]
  hubRows = [hubRow("skill:mcp-builder", "mcp-builder", "skill", "reload-pending", "reload-waiting"), hubRow("skill:brand-guidelines", "brand-guidelines", "skill", "available")]
  mount("connectors")
  // 默认关闭的连接器:状态一句「未开启」,动作是「开启」,点下去走原来的启用通道。
  await waitFor(() => expect(q("[data-installed-row='mcp:fetch'] .codepuppy-ext-kit-desc")?.textContent).toBe(zh["codepuppy.ext.notOn"]))
  const enable = q("[data-installed-row='mcp:fetch'] [data-enable-row]")
  expect(enable?.textContent).toBe(zh["codepuppy.ext.turnOn"])
  click(enable)
  await waitFor(() => expect(calls.setInstallState).toEqual([expect.objectContaining({ name: "fetch", state: "enabled" })]))
  // 待生效:说「待生效 · 对话空闲后自动生效」,动作是「立即生效」;已生效的行照常描述 +「…」。
  click(q("[data-tab='skills']"))
  await waitFor(() => expect(q("[data-installed-row='skill:mcp-builder'] [data-hub-state='reload-pending']")).toBeInstanceOf(HTMLElement))
  expect(q("[data-installed-row='skill:mcp-builder'] .codepuppy-ext-kit-desc")?.textContent).toBe(
    `${zh["codepuppy.ext.hubStatePending"]} · ${zh["codepuppy.ext.hubReasonWaiting"]}`,
  )
  expect(q("[data-installed-row='skill:mcp-builder'] [data-hub-reload-now]")?.textContent).toBe(zh["codepuppy.ext.hubReloadNow"])
  expect(html(q("[data-installed-row='skill:brand-guidelines'] [data-hub-reload-now]"))).toBeNull()
  expect(q("[data-installed-row='skill:brand-guidelines'] [data-more]")).toBeInstanceOf(HTMLElement)
})

test("AC5 每页「已安装」组上的「全部更新」只更新这一页的条目(显示与执行同一判据)", async () => {
  reset()
  // 两条都落后于目录版本:一条技能(技能页)、一条连接器(连接器页)。技能排在前面 ——
  // 不按页过滤的实现会在连接器页先去更新那个技能。
  const old = "0.0.1" // 目录条目版本是 1.0.x(随包目录 `mcp:fetch` 1.0.1、`skill:conventional-commits` 1.0.0;`#1889` 起 safe-refactor 随 package:dev-kit 发)
  receipts = [
    { ...receipt("skill:conventional-commits", "conventional-commits", "skill"), version: old },
    { ...receipt("mcp:fetch", "fetch", "mcp"), version: old },
  ]
  mount("connectors")
  await waitFor(() => expect(q("[data-installed-row='mcp:fetch'] [data-update-row]")).toBeInstanceOf(HTMLElement))
  // #2000(裁决):连接器页的已装项在目录里原位,「全部更新」在页头,不另起一行「已安装」。
  const updateAll = () => qa(".codepuppy-ext-grp-h .codepuppy-ext-link").find((node) => node.textContent === zh["codepuppy.ext.updateAll"]) ?? null
  const headerUpdateAll = () => q(".codepuppy-ext-pagehd [data-update-all]")
  expect(headerUpdateAll()?.textContent).toBe(zh["codepuppy.ext.updateAll"])
  expect(q("[data-group-id='installed']")).toBeNull()
  click(headerUpdateAll())
  // 连接器的更新走确认框重装(既有行为);技能一条都不许被碰。
  await waitFor(() => expect(q("[role='dialog']")).toBeInstanceOf(HTMLElement))
  expect(calls.installCatalog).toEqual([])
  click(qa("[role='dialog'] .a-dialog-footer .a-btn")[0]!)
  await waitFor(() => expect(html(q("[role='dialog']"))).toBeNull())
  // 技能页的「全部更新」只更新技能,不弹连接器的确认框;0.3.7 r2:四个频道的「全部更新」都在页头。
  click(q("[data-tab='skills']"))
  await waitFor(() => expect(q(".codepuppy-ext-pagehd input[type='search']")?.getAttribute("placeholder")).toBe(zh["codepuppy.ext.searchSkills"]))
  await waitFor(() => expect(headerUpdateAll()).toBeInstanceOf(HTMLElement))
  expect(updateAll()).toBeNull()
  click(headerUpdateAll())
  await waitFor(() => expect(calls.installCatalog).toEqual([expect.objectContaining({ catalogId: "skill:conventional-commits" })]))
  expect(html(q("[role='dialog']"))).toBeNull()
})

test("AC7 进不了详情页的默认关闭行:行上「开启」,「…」里只剩移除,不再重复一个「开启」", async () => {
  reset()
  receipts = [{ ...receipt("user:local-notes", "local-notes", "skill"), origin: "imported", version: undefined }]
  inventoryRows = [inventoryRow("user:local-notes", "local-notes", "skill", "disabled")]
  mount("skills")
  await waitFor(() => expect(q("[data-installed-row='skill:local-notes'] [data-enable-row]")).toBeInstanceOf(HTMLElement))
  const row = q("[data-installed-row='skill:local-notes']")!
  expect(q(".codepuppy-ext-kit-desc", row)?.textContent).toBe(zh["codepuppy.ext.notOn"])
  // 没有目录条目 ⇒ 进不了详情页 ⇒「…」留着,移除入口不丢;但「开启」只出现一次。
  expect(await openMenu(q("[data-more]", row))).toEqual(["remove"])
  // 装完默认关闭的提示指向的正是这颗「开启」(原来指向已拆掉的「已安装」页签与开关)。
  expect(zh["codepuppy.ext.addedDisabled"]).toContain(zh["codepuppy.ext.turnOn"])
  expect(zh["codepuppy.ext.addedDisabled"]).not.toContain("开关")
})

// #1658: prod installs.json, captured read-only on 2026-11-06; package uses ext-ipc.ts's real projection.
const cloudReceipt: Receipt = { id: "cloud:image", name: "image", type: "cloud", scope: "global", version: "1.0.0", installedAt: "2026-11-06T03:45:05.599Z", origin: "catalog" }
const cloudPackage: InstalledPackageV1 = { packageId: "package:cloud-image", desiredState: "enabled", installedGraphDigest: "sha256:041379893d634d990cbff7aa630239eaf7d92cfd668c41f3bfebd6a4d58e1e19", displayName: null, rootComponentName: "image", version: "1.0.0", origin: "catalog", components: [{ componentId: "cloud:image", kind: "cloud", name: "image", required: true, desiredState: "enabled" }] }
async function installedCloud() {
  reset()
  receipts = [cloudReceipt]
  installedPackages = [structuredClone(cloudPackage)]
  inventoryRows = [inventoryRow("cloud:image", "image", "cloud", "enabled")]
  const manifest = catalogFixture().usable.find(item => item.manifest.id === cloudPackage.packageId)!.manifest
  const view = await evaluatePackageForHost(manifest)
  expect(view.verdict).toBe("compatible")
  remoteCatalog = { source: "remote", catalog: { version: bundledCatalog.version, entries: bundledCatalog.entries, packages: [view] } }
}

test("#1658 AC1 installed cloud package and component use catalog names and cloud type, including legacy graphs", async () => {
  for (const displayName of [null, "云端图片生成"]) {
    await installedCloud()
    installedPackages[0].displayName = displayName
    mount()
    await waitFor(() => expect(q("[data-installed-package] b")?.textContent).toBe("云端图片生成"))
    expect(q("[data-installed-row='cloud:image']")).toBeNull()
    expect(q("[data-installed-package] .codepuppy-ext-type-pill")?.textContent).toBe("云能力")
    expect(q("[data-installed-package]")?.textContent).not.toContain("技能")
  }
})

test("#1658 AC2 installed cloud catalog card says installed and cannot add again; missing receipt remains addable", async () => {
  for (const installed of [true, false]) {
    await installedCloud()
    if (!installed) { receipts = []; installedPackages = [] }
    mount()
    await waitFor(() => expect(q(installed ? "[data-installed-package] [data-more]" : "[data-package-card] [data-iact]")).toBeInstanceOf(HTMLElement))
    if (installed) expect(q("[data-package-card]")).toBeNull()
    expect(calls.installCatalog).toEqual([])
  }
})

test("#1658 AC3 cloud verification identifies connection, tools or policy; raw details stay collapsed", async () => {
  for (const [code, detail, text] of [
    ["cloud-connection", "cloud access is recovering", "云连接尚未通过核验"],
    ["cloud-tools", "cloud_dispatch is not in this directory's tool list", "工具清单尚未通过核验"],
    ["cloud-policy", "cloud_dispatch is ask by tool policy", "权限策略尚未通过核验"],
  ]) {
    await installedCloud()
    hubRows = [{ ...hubRow("cloud:image", "image", "cloud", "installed"), stateReason: { code, detail } }]
    mount()
    await waitFor(() => expect(q("[data-installed-package='package:cloud-image'] .codepuppy-ext-kit-desc")?.textContent).toBe(`已安装 · ${text}`))
    const row = q("[data-installed-package='package:cloud-image']")!
    // #2000(样张 #hub-stage-install):已安装卡不带开发者详情,原文不在卡上。
    expect(q("details", row)).toBeNull()
    expect(row.textContent).not.toContain(detail)
    expect(q(".codepuppy-ext-kit-desc", row)?.getAttribute("title")).toBeNull()
  }
})

test("#1897 H1 连接器页不再有云连接器行:桌面云 MCP 退役,云能力只在「Code Puppy 云」一组里", async () => {
  for (const auth of [LOGGED_OUT, { status: "logged-in", mode: "platform", platformStatus: "ready" } as const]) {
    reset()
    authStateForCase = auth
    mount()
    await waitFor(() => expect(q("[data-group='cloud']")).toBeInstanceOf(HTMLElement))
    expect(html(q("[data-cloud-connector]"))).toBeNull()
    expect(q("#root")?.textContent).not.toContain("云连接器")
  }
})

test("#1897 H2 云能力卡的灰显跟登录态走:登录且平台就绪(含自带 Key)不灰,恢复中与未登录灰", async () => {
  for (const [auth, dim] of [
    [{ status: "logged-in", mode: "byok", platformStatus: "ready" }, false],
    [{ status: "logged-in", mode: "platform", platformStatus: "ready" }, false],
    [{ status: "logged-in", mode: "platform", platformStatus: "recovering" }, true],
    [LOGGED_OUT, true],
  ] as const) {
    await installedCloud()
    receipts = []
    installedPackages = []
    authStateForCase = auth
    mount()
    await waitFor(() => expect(q(`[data-group='cloud'] [data-package-card='${cloudPackage.packageId}']`)).toBeInstanceOf(HTMLElement))
    expect(q(`[data-group='cloud'] [data-package-card='${cloudPackage.packageId}']`)!.hasAttribute("data-dim"), JSON.stringify(auth)).toBe(dim)
  }
})

// ── `#1691`「未恢复问题」入口的「查看」定位到出问题的那一行 ─────────────────────────────────────────
// 入口一侧(「查看」把服务身份交给 hub)的判据在 background-problem-watcher.test.ts;这里断言 hub 一侧:
// 目标行滚到可见、高亮约 2 秒后消退,目标不在时照常打开、什么都不高亮。滚动只记录调用(happy-dom 不排版)。
const scrolled: string[] = []
HTMLElement.prototype.scrollIntoView = function (this: HTMLElement) {
  scrolled.push(this.getAttribute("data-installed-row") ?? "?")
}
const locatedRows = () => qa("[data-located]").map((node) => node.getAttribute("data-installed-row"))
const twoConnectors = () => [receipt("mcp:markitdown", "markitdown", "mcp"), { ...receipt("user:notes-mcp", "notes-mcp", "mcp"), origin: "created", version: undefined }]

test("#1691 AC-01 查看定位的连接器行:hub 打开后那一行滚到可见并高亮,约 2 秒后自行消退;别的行不动", async () => {
  reset()
  scrolled.length = 0
  receipts = twoConnectors()
  // 与真实路径同序:先由「查看」打开 hub 并给出目标,行随数据到达后才出现。
  openExtHubAt("connectors", "mcp:notes-mcp")
  mount()
  await waitFor(() => expect(locatedRows()).toEqual(["mcp:notes-mcp"]))
  expect(q("[data-installed-row='mcp:markitdown']")).toBeInstanceOf(HTMLElement)
  expect(scrolled).toEqual(["mcp:notes-mcp"])
  await new Promise((resolve) => setTimeout(resolve, 1_500))
  expect(locatedRows(), "still highlighted before ~2 s").toEqual(["mcp:notes-mcp"])
  await new Promise((resolve) => setTimeout(resolve, 700))
  expect(locatedRows(), "highlight fades by itself after ~2 s").toEqual([])
  expect(scrolled, "located once, not again on re-render").toEqual(["mcp:notes-mcp"])
  setExtHubOpen(false)
})

test("#1691 AC-02 查看指向的连接器已不在:页面照常打开、不报错、不高亮任何行;关掉 hub 后目标作废", async () => {
  reset()
  scrolled.length = 0
  receipts = twoConnectors()
  openExtHubAt("connectors", "mcp:uninstalled-one")
  mount()
  await waitFor(() => expect(q("[data-installed-row='mcp:notes-mcp']")).toBeInstanceOf(HTMLElement))
  await flush()
  expect(qa(".codepuppy-ext-tab").length).toBe(4)
  expect(locatedRows()).toEqual([])
  expect(scrolled).toEqual([])
  expect(qa("[role='alert']").map((node) => node.textContent)).toEqual([])
  setExtHubOpen(false)
  expect(takeHubLocateTarget("mcp:uninstalled-one"), "a stale target does not survive closing the hub").toBe(false)
})

async function realInstalledPackage(index: number, state: "enabled" | "disabled" = "enabled") {
  const { hubPackageFixture } = await import("./hub-package.fixture")
  const sample = hubPackageFixture()
  const entry = sample.packages[index]!
  const view = await evaluatePackageForHost(entry)
  remoteCatalog = { source: "remote", catalog: { version: "hub-real", entries: bundledCatalog.entries, packages: [view] } }
  installedPackages = [{ packageId: entry.id, installedGraphDigest: "sha256:" + "c".repeat(64), displayName: entry.presentation!.displayName!, rootComponentName: entry.entries[0]!.sourceName, version: entry.version ?? null, origin: "catalog", desiredState: state, components: entry.entries.map((component) => ({ componentId: component.id, kind: component.kind as InstalledPackageV1["components"][number]["kind"], name: component.sourceName, required: true, desiredState: state })) }]
  receipts = installedPackages[0]!.components.map((component) => receipt(component.componentId, component.name, component.kind))
  return entry
}
const componentNames = (kind: string) => qa(`[data-package-detail] [data-package-component-group="${kind}"] [data-package-component-name]`).map((node) => node.textContent)
async function managePackage(packageId: string) {
  // 0.3.7 r2:含不止一个条目的扩展包只在「扩展包」频道成一张整包卡(连接器 / 技能 / 助手频道列包里的条目)。
  await flush()
  if (!q(`[data-installed-package="${packageId}"]`)) setHubSection("packages")
  await waitFor(() => expect(q(`[data-installed-package="${packageId}"]`)).toBeInstanceOf(HTMLElement))
  click(q(`[data-installed-package="${packageId}"] [data-more]`))
  await waitFor(() => expect(q('[data-menu-item="manage"]')).toBeInstanceOf(HTMLElement))
  click(q('[data-menu-item="manage"]'))
  // r1:管理页默认进入第一个有内容的能力页。
  await waitFor(() => expect(q('[data-package-detail] [data-detail-tab]')).toBeInstanceOf(HTMLElement))
  await openSettingsTab()
}
/** r1 统一顶层能力页签。 */
async function openDetailTab(label: "连接器" | "工具" | "技能" | "助手" | "调用记录") {
  const tab = Array.from(document.querySelectorAll<HTMLElement>('[data-package-detail] [role="tab"]')).find((node) => node.textContent?.startsWith(label))!
  for (const type of ["pointerdown", "mousedown", "pointerup", "mouseup", "click"]) tab.dispatchEvent(new MouseEvent(type, { bubbles: true, button: 0 }))
  await waitFor(() => expect(document.querySelector(`[data-package-detail] [data-detail-tab="${({ 连接器: "connectors", 工具: "tools", 技能: "skills", 助手: "agents", 调用记录: "calls" })[label]}"]`)).toBeInstanceOf(HTMLElement))
}
async function openSettingsTab() {
  await waitFor(() => expect(document.querySelector('[data-package-detail] [data-detail-tab]')).toBeInstanceOf(HTMLElement))
  expect(Array.from(document.querySelectorAll('[data-package-detail] [role="tab"]')).some(node => node.textContent === "设置")).toBe(false)
}


test("package idle switch converges from applying to off on the existing event and can turn on again", async () => {
  reset()
  const entry = await realInstalledPackage(0)
  packageAuthorizationItems = [{ kind: "secret", componentId: entry.entries[0]!.id, prerequisiteId: "GITHUB_PERSONAL_ACCESS_TOKEN", serviceName: "github", label: "GITHUB_PERSONAL_ACCESS_TOKEN", saved: false }]
  mcpStates.github = { status: "connected" }
  projections = [statusOf(entry.id, "needs_config")]
  mount()
  await waitFor(() => expect(q('[data-installed-package]')?.textContent).toContain("待配置"))
  leaveApplying = true
  click(q('[data-installed-package] [data-more]'))
  click(q('[role="switch"]'))
  await waitFor(() => expect(q('[data-installed-package]')?.textContent).toContain("正在生效"))
  expect(calls.packageState).toEqual([{ packageId: entry.id, state: "disabled" }])
  expect(document.body.textContent).not.toContain("这轮回答结束后生效")
  expect(q('[data-hub-reload-now]')).toBeNull()
  mcpStates.github = { status: "disabled" }
  hubRows = [hubRow(entry.entries[0]!.id, "github", "mcp", "installed")]
  projections = [statusOf(entry.id, "disabled")]
  refreshHub()
  await waitFor(() => expect(q('[data-installed-package]')?.textContent).toContain("已关闭"))
  leaveApplying = false
  projections = [statusOf(entry.id, "needs_config")]
  click(q('[data-installed-package] [data-more]'))
  click(q('[role="switch"]'))
  await waitFor(() => expect(calls.packageState).toHaveLength(2))
  await waitFor(() => expect(q('[data-installed-package]')?.textContent).toContain("待配置"))
  expect(q('[data-installed-row="mcp:github"]')).toBeNull()
})

// `#1724`(签名 0.2.1 实测 12-state-poll):缺令牌的 MCP 引擎侧连不上 ⇒ hub-view 一直给 reload-pending,
// 行停在「正在生效」20 分钟以上。开启状态下缺前置项必须压过「待重载」,显示真实缺的东西。
test("enabled package missing its token shows the prerequisite even while its connector row stays reload-pending", async () => {
  reset()
  const entry = await realInstalledPackage(0)
  packageAuthorizationItems = [{ kind: "secret", componentId: entry.entries[0]!.id, prerequisiteId: "GITHUB_PERSONAL_ACCESS_TOKEN", serviceName: "github", label: "GITHUB_PERSONAL_ACCESS_TOKEN", saved: false }]
  mcpStates.github = { status: "failed", error: "MCP failed" }
  hubRows = [hubRow(entry.entries[0]!.id, "github", "mcp", "reload-pending", "not-loaded"), hubRow(entry.id, "github", "package", "reload-pending", "not-loaded")]
  // #2000:缺什么由 main 的投影说(needs_config ⇒「待配置」),行不再按授权清单 / 三档状态另推。
  projections = [statusOf(entry.id, "needs_config")]
  mount()
  await waitFor(() => expect(q('[data-installed-package] [data-prerequisite]')?.textContent).toBe("待配置"))
  expect(q('[data-installed-package]')?.textContent).not.toContain("正在生效")
})

// `#1724`(编排器裁决,BR-04 显示准确状态):本地 MCP 握手失败后,hub-view 的核验一直不过 ⇒ reload-pending,包行停在
// 「正在生效」;失败原因若露出,也是引擎原文英文。失败要压过「待重载」,说的是本地化的短原因;原文留在开发者详情。
// 引擎状态按真实形状(带前缀)从假引擎回出,经生产的 mcpStatus(去掉 `[codepuppy:<码>]` 前缀、码进 `code`)。
test("enabled package whose local connector failed to start shows a localized failure instead of applying forever", async () => {
  reset()
  const entry = await realInstalledPackage(0)
  packageAuthorizationItems = [{ kind: "secret", componentId: entry.entries[0]!.id, prerequisiteId: "GITHUB_PERSONAL_ACCESS_TOKEN", serviceName: "github", label: "GITHUB_PERSONAL_ACCESS_TOKEN", saved: true }]
  mcpStates.github = { status: "failed", error: "[codepuppy:handshake_timeout] Request timed out (handshake_timeout)" }
  hubRows = [hubRow(entry.entries[0]!.id, "github", "mcp", "reload-pending", "not-loaded"), hubRow(entry.id, "github", "package", "reload-pending", "not-loaded")]
  // #2000:状态词只读投影;卡上只有名称、状态词与一行说明 —— 原因在详情页与问题入口。
  projections = [statusOf(entry.id, "error", { components: [{ componentId: entry.entries[0]!.id, kind: "mcp", name: "github", auth: { kind: "not_required" }, connection: { kind: "disconnected", error: mcpStates.github.error, canReconnect: true }, loaded: "loaded" }] })]
  mount()
  await waitFor(() => expect(q('[data-installed-package] [data-row-status]')?.textContent).toBe("未能启用"))
  expect(q('[data-installed-package]')?.textContent).not.toContain("正在生效")
  expect(q('[data-installed-package]')?.textContent).not.toContain("Request timed out")
  expect(q('[data-installed-package] details')).toBeNull()
})

test("catalog connector row with a start failure shows the localized short reason, never the engine's English text", async () => {
  reset()
  receipts = [receipt("mcp:markitdown", "markitdown", "mcp")]
  mcpStates.markitdown = { status: "failed", error: "[codepuppy:spawn_failed] Connection closed: MCP server process exited with code 3 (spawn_failed)" }
  hubRows = [hubRow("mcp:markitdown", "markitdown", "mcp", "reload-pending", "not-loaded")]
  mount()
  await waitFor(() => expect(q("[data-installed-row='mcp:markitdown'] .codepuppy-ext-kit-desc[data-err]")?.textContent).toBe("未能启动"))
  expect(q("[data-installed-row='mcp:markitdown'] .codepuppy-ext-kit-desc")?.getAttribute("title")).toContain("exited with code 3")
})

// `#1724`(体验约定不露内部原因码;BR-04):重载失败时 main 给的是内部英文原因(如 `official-connector-needs-reentry…`),
// 包行只说本地化的短原因,原文进开发者详情。
test("package whose last reload failed shows a localized short reason and keeps main's raw reason in developer details", async () => {
  reset()
  const entry = await realInstalledPackage(0)
  packageAuthorizationItems = [{ kind: "secret", componentId: entry.entries[0]!.id, prerequisiteId: "GITHUB_PERSONAL_ACCESS_TOKEN", serviceName: "github", label: "GITHUB_PERSONAL_ACCESS_TOKEN", saved: true }]
  const raw = "official-connector-needs-reentry: runtime refresh failed"
  hubRows = [{ ...hubRow(entry.entries[0]!.id, "github", "mcp", "reload-pending"), stateReason: { code: "reload-failed", detail: raw } }]
  projections = [statusOf(entry.id, "error")]
  mount()
  await waitFor(() => expect(q('[data-installed-package] [data-row-status]')?.textContent).toBe("未能启用"))
  // #2000:main 的原文不上卡(没有开发者详情),三档状态的「上次未能生效」也不再是第二个说法。
  expect(q('[data-installed-package]')?.textContent).not.toContain(raw)
  expect(q('[data-installed-package]')?.textContent).not.toContain("上次未能生效")
  expect(q('[data-installed-package] details')).toBeNull()
})

test("package switch reflects failed and completed main results without a second apply action", async () => {
  reset()
  const entry = await realInstalledPackage(0, "disabled")
  stateFailure = "fixture: package write failed"
  projections = [statusOf(entry.id, "disabled")]
  mountToasts()
  mount()
  await waitFor(() => expect(q('[data-installed-package]')?.textContent).toContain("已关闭"))
  expect(q('.a-toast[data-kind="error"]')).toBeNull()
  click(q('[data-installed-package] [data-more]'))
  click(q('[role="switch"]'))
  // #2000:操作失败说一次(提示条),不钉在卡上。
  await waitFor(() => expect(q('.a-toast[data-kind="error"]')).toBeInstanceOf(HTMLElement))
  expect(q('[data-package-error]')).toBeNull()
  click(q('[data-installed-package] [data-more]'))
  expect(q('[role="switch"]')?.getAttribute("aria-checked")).toBe("false")
  stateFailure = undefined
  click(q('[role="switch"]'))
  await waitFor(() => expect(installedPackages[0]?.desiredState).toBe("enabled"))
  await waitFor(() => expect(q('[data-installed-package]')?.textContent).not.toContain("正在生效"))
  expect(q('[data-hub-reload-now]')).toBeNull()
  expect(document.body.textContent).not.toContain("这轮回答结束后生效")
})

// #2000 UX-03:管理页「填写 / 更换」「配置」「登录」与安装后、列表行上的是同一组对话框(样张 #hub-stage-api-key /
// #hub-stage-oauth):密钥框经 main 的 `extensions.saveCredentials` 存进这个包的这一份;旧账户对话框已删。
test("#2000 detail 填写 opens the one key dialog for this copy, links to where the token is issued, and saves through main's credential write", async () => {
  reset()
  const entry = await realInstalledPackage(0, "disabled")
  const prerequisiteId = "GITHUB_PERSONAL_ACCESS_TOKEN"
  packageAuthorizationItems = [{ kind: "secret", componentId: entry.entries[0]!.id, prerequisiteId, serviceName: "github", label: "GITHUB_PERSONAL_ACCESS_TOKEN", saved: false }]
  projections = [statusOf(entry.id, "disabled")]
  mount()
  await managePackage(entry.id)
  expect(q('[data-package-detail]')?.textContent).toContain("定制中心")
  expect(q('[data-package-detail]')?.textContent).toContain(entry.version)
  click(q('[data-package-secret]'))
  await waitFor(() => expect(q(`[data-stage-api-key="${entry.id}"]`)).toBeInstanceOf(HTMLElement))
  expect(q(".ui-dialog")?.textContent).toContain("配置 " + entry.presentation!.displayName! + " 密钥")
  expect(q(".ui-dialog")?.textContent).not.toContain("GITHUB_PERSONAL_ACCESS_TOKEN")
  click(q("[data-get-api-key]"))
  expect(calls.links).toEqual(["https://github.com/settings/personal-access-tokens/new"])
  const input = () => q<HTMLInputElement>(`[data-stage-api-key="${entry.id}"] input`)!
  expect(input().type).toBe("password")
  input().value = "invalid-hub-token-canary-r2"
  input().dispatchEvent(new Event("input", { bubbles: true }))
  click(q("[data-stage-cancel]"))
  await waitFor(() => expect(q("[data-stage-api-key]")).toBeNull())
  expect(credentialSaves).toEqual([])
  click(q('[data-package-secret]'))
  await waitFor(() => expect(input()?.value).toBe(""))
  input().value = "invalid-hub-token-canary-r2"
  input().dispatchEvent(new Event("input", { bubbles: true }))
  await flush()
  click(q("[data-stage-save]"))
  await waitFor(() => expect(credentialSaves).toEqual([{ packageId: entry.id, scopeKey: "", componentId: entry.entries[0]!.id, values: { [prerequisiteId]: "invalid-hub-token-canary-r2" } }]))
  await waitFor(() => expect(q("[data-stage-api-key]")).toBeNull())
  expect(calls.packageSecrets).toEqual([])
  expect(document.body.textContent).not.toContain("invalid-hub-token-canary-r2")
  expect(installedPackages[0]?.desiredState).toBe("disabled")
  expect(calls.installPackage).toEqual([])
})

test("#2000 detail 配置 edits the package's settings and connector versions in the same dialog and the same main write", async () => {
  reset()
  const entry = await realInstalledPackage(0, "disabled")
  packageAuthorizationItems = [
    { kind: "option", componentId: "bundle:github", prerequisiteId: "github#option:url", serviceName: "github", label: "Server URL", key: "url", type: "string", description: "Where your server runs", required: false, sensitive: false, configured: true, value: "http://localhost:3000" },
    { kind: "mcp-version", componentId: entry.entries[0]!.id, prerequisiteId: "github#version", serviceName: "github", label: "github", key: entry.entries[0]!.id, token: "github-mcp@latest", value: "1.2.0" },
  ]
  projections = [statusOf(entry.id, "disabled")]
  mount()
  await managePackage(entry.id)
  const configure = () => qa("[data-package-detail] [data-package-secret]").find((button) => button.textContent === "配置")
  await waitFor(() => expect(configure()).toBeInstanceOf(HTMLElement))
  click(configure()!)
  await waitFor(() => expect(q(`[data-stage-api-key="${entry.id}"]`)).toBeInstanceOf(HTMLElement))
  expect(q(".ui-dialog")?.textContent).toContain(entry.presentation!.displayName! + " 设置")
  expect(q(".ui-dialog")?.textContent).toContain("Where your server runs")
  expect(q(".ui-dialog")?.textContent).toContain("留空使用原命令：github-mcp@latest")
  const url = qa(`[data-stage-api-key="${entry.id}"] input[type="text"]`)[0] as HTMLInputElement
  expect(url.value).toBe("http://localhost:3000")
  url.value = "http://localhost:4000"
  url.dispatchEvent(new Event("input", { bubbles: true }))
  await flush()
  click(q("[data-stage-save]"))
  await waitFor(() => expect(credentialSaves).toEqual([{ packageId: entry.id, scopeKey: "", componentId: entry.entries[0]!.id, values: { "github#option:url": "http://localhost:4000", "github#version": "1.2.0" } }]))
  expect(calls.packageSecrets).toEqual([])
})

test("#2000 detail 登录 opens the one sign-in dialog; a sign-in that cannot finish says why and offers 重试", async () => {
  reset()
  const entry = await realInstalledPackage(1, "disabled")
  packageAuthorizationItems = [{ kind: "mcp-oauth", componentId: "mcp:supabase", prerequisiteId: "mcp:supabase#oauth", serviceName: "supabase", label: "Supabase", authenticated: false, status: "disabled" }]
  mcpStates.supabase = { status: "disabled" }
  projections = [statusOf(entry.id, "disabled")]
  mount()
  await managePackage(entry.id)
  click(q('[data-package-login]'))
  await waitFor(() => expect(q(`[data-stage-oauth="${entry.id}"]`)?.getAttribute("data-stage-phase")).toBe("intro"))
  expect(q(".ui-dialog")?.textContent).toContain("将在浏览器中完成登录")
  expect(calls.auth).toEqual([])
  // 这台替身引擎没有登录服务:登录连不上 ⇒ 框里说原因,给「重试」,不是「重置登录配置」。
  click(q("[data-stage-authorize]"))
  await waitFor(() => expect(q(`[data-stage-oauth="${entry.id}"]`)?.getAttribute("data-stage-phase")).toBe("failed"))
  expect(q("[data-stage-failure]")?.textContent).toBe("连不上登录服务，请检查网络后重试")
  expect(q("[data-stage-retry]")?.textContent).toBe("重试")
  expect(q("[data-stage-reset-auth]")).toBeNull()
  expect(installedPackages[0]?.packageId).toBe(entry.id)
  expect(calls.installPackage).toEqual([])
})

test("package management uses the existing permission editor and removes once without component remnants", async () => {
  reset()
  const entry = await realInstalledPackage(1)
  mount()
  await managePackage(entry.id)
  // `#1724`:按类型列出名字,不是计数。
  if (entry.entries.some(component => component.kind === "skill" || component.kind === "command")) {
    await openDetailTab("技能")
    await waitFor(() => expect(componentNames("skill")).toEqual(entry.entries.filter(component => component.kind === "skill" || component.kind === "command").map(component => component.sourceName)))
  }
  await openDetailTab("连接器")
  expect(qa("[data-connector]")).toHaveLength(entry.entries.filter(component => component.kind === "mcp").length)
  // #2000:权限在「工具」页里就是现成的工具设置,只列这个包自己的服务,没有整页的标题与说明。
  await openDetailTab("工具")
  expect(q('[data-detail-tab="tools"] [data-tools-live]')).toBeInstanceOf(HTMLElement)
  // 没有打开项目时权限编辑器经默认对话目录读全局(#2000 UX-04),不再停在「先打开一个项目」。
  expect(q('[data-detail-tab="tools"] [data-tools-state="no-project"]')).toBeNull()
  expect(q('[data-detail-tab="tools"] .codepuppy-settings-section-head')).toBeNull()
  click(q('[data-package-detail] [data-more]'))
  const remove = q('[data-menu-item="remove-package"]')!
  let finishRemoval: () => void = () => {}
  removalPending = new Promise<void>((resolve) => { finishRemoval = resolve })
  click(remove)
  await waitFor(() => expect(calls.packageRemove).toHaveLength(1))
  // A second activation admitted while the first IPC is unresolved must hit the action guard.
  // Use a live menu node; remove disabled only to model an already-admitted activation.
  click(q('[data-package-detail] [data-more]'))
  const again = q<HTMLButtonElement>('[data-menu-item="remove-package"]')!
  expect(again.isConnected).toBe(true)
  expect(again.disabled).toBe(true)
  again.disabled = false
  click(again)
  await flush()
  expect(calls.packageRemove).toHaveLength(1)
  finishRemoval()
  await waitFor(() => expect(calls.packageRemove).toEqual([entry.id]))
  await waitFor(() => expect(q('[data-installed-package]')).toBeNull())
  // DESIGN-v033-core-reliability §4.4(#1919):整包移除后的收敛由 main 在账本提交时发起,渲染进程不补发重载。
  await flush()
  expect(calls.reloadRequest).toEqual([])
  expect(q('[data-installed-row="mcp:supabase"]')).toBeNull()
  expect(q('[data-installed-row="skill:supabase"]')).toBeNull()
  expect(document.body.textContent).not.toContain(entry.id)
})

test("graph marketplace source and notRunning facts reach the installed row and the same management page", async () => {
  // Renderer boundary variants of the real GitHub package; source shape is DESIGN v5 §4.4,
  // repository and abbreviated pinned commit come from its captured E-02 sample.
  for (const ecosystem of ["claude", "codex"] as const) {
    reset()
    const entry = await realInstalledPackage(0)
    Object.assign(installedPackages[0]!, {
      origin: "imported-claude",
      source: { kind: "marketplace", ecosystem, repository: "anthropics/claude-plugins-official", commit: "b5b01ac4", path: "external_plugins/github", entryName: "github" },
      notRunning: [{ kind: "plugin", sourceName: "native-addon", reason: "native-js-plugin" }],
    })
    mount()
    const source = ecosystem === "claude" ? "Claude 插件市场" : "Codex 插件市场"
    await waitFor(() => expect(q('[data-installed-package]')?.textContent).toContain(source))
    // #2000:状态词只读投影(这里没有投影 ⇒ 不写状态);没在运行的部分照旧是说明行的事实。
    expect(q('[data-installed-package] [data-row-status]')).toBeNull()
    expect(q('[data-installed-package]')?.textContent).toContain("Code Puppy 不在引擎里运行第三方插件代码")
    await managePackage(entry.id)
    expect(q('[data-package-detail]')?.textContent).toContain(source)
    expect(q('[data-package-detail]')?.textContent).not.toContain("本地文件夹")
    expect(q('[data-package-detail]')?.textContent).toContain("anthropics/claude-plugins-official")
    expect(q('[data-package-detail]')?.textContent).toContain("b5b01ac4")
    expect(q('[data-package-detail]')?.textContent).toContain("native-addon")
    expect(q('[data-package-detail]')?.textContent).toContain("未能启用：Code Puppy 不在引擎里运行第三方插件代码")
    expect(q('[data-package-detail]')?.textContent).not.toContain("native-js-plugin")
  }
})

test("language server runtime states reach the enabled installed row on its reason line", async () => {
  // Renderer boundary values in the design v3.4 R-l DTO; the program name is the real pyright-lsp command.
  for (const [state, detail, text, failed] of [
    ["dependency-missing", "pyright-langserver", "pyright · 本机缺少程序 pyright-langserver", true],
    ["diagnostics-ready", undefined, "pyright · 语言服务诊断已就绪", false],
  ] as const) {
    reset()
    await realInstalledPackage(0)
    Object.assign(installedPackages[0]!, { desiredState: "enabled", languageServers: [{ sourceName: "pyright", state, ...(detail ? { detail } : {}) }] })
    mount()
    await waitFor(() => expect(q('[data-installed-package]')?.textContent).toContain(text))
    // #2000:说明行写语言服务的状态;名称旁的状态词只读投影,不按说明行另推「未能启用」。
    expect(q('[data-installed-package] [data-row-status]')).toBeNull()
    void failed
  }
  reset()
  await realInstalledPackage(0)
  Object.assign(installedPackages[0]!, { desiredState: "disabled", languageServers: [{ sourceName: "pyright", state: "dependency-missing", detail: "pyright-langserver" }] })
  mount()
  await waitFor(() => expect(q('[data-installed-package]')).toBeInstanceOf(HTMLElement))
  expect(q('[data-installed-package]')?.textContent).not.toContain("pyright-langserver")
})

test("openPackageManagement opens the requested installed identity from another tab without installing", async () => {
  reset()
  await realInstalledPackage(0)
  const github = installedPackages[0]!
  await realInstalledPackage(1)
  const supabase = installedPackages[0]!
  installedPackages = [github, supabase]
  receipts = installedPackages.flatMap((pack) => pack.components.map((component) => receipt(component.componentId, component.name, component.kind)))
  // 0.3.7 r2:整包卡在「扩展包」频道。
  mount("packages")
  await waitFor(() => expect(q('[data-installed-package="package:supabase"]')).toBeInstanceOf(HTMLElement))
  expect(typeof openPackageManagement).toBe("function")
  openPackageManagement(github.packageId)
  await waitFor(() => expect(q('[data-package-detail]')?.getAttribute("data-package-detail")).toBe(github.packageId))
  expect(extHubOpen()).toBe(true)
  // #2000:管理页不带定制中心的页头与页签(样张 #hub-stage-status),分类仍是这个包所在的那一类。
  expect(hubSection()).toBe("connectors")
  expect(q(".codepuppy-ext-pagehd")).toBeNull()
  expect(q('[data-package-detail="package:supabase"]')).toBeNull()
  openPackageManagement(supabase.packageId)
  await waitFor(() => expect(q('[data-package-detail]')?.getAttribute("data-package-detail")).toBe(supabase.packageId))
  await openSettingsTab()
  await openDetailTab("技能")
  await waitFor(() => expect(componentNames("skill")).toEqual(supabase.components.filter(component => component.kind === "skill" || component.kind === "command").map(component => component.name)))
  await openDetailTab("连接器")
  expect(qa("[data-connector]")).toHaveLength(supabase.components.filter(component => component.kind === "mcp").length)
  expect(calls.installPackage).toEqual([])
  expect(calls.packageState).toEqual([])
  openPackageManagement("package:removed")
  await waitFor(() => expect(q('[data-package-detail]')).toBeNull())
})

// #1994 §4.3.3(样张 #hub-stage-status / #hub-stage-oauth):管理页顶部两行状态只读 main 的投影;从问题入口点「去授权」
// 带着 prompt_oauth 进来 ⇒ 授权对话框直接打开;账户段不再重复那一行登录。
test("#1994 package management shows the two stage rows from the projection and opens the OAuth step on request", async () => {
  reset()
  const entry = await realInstalledPackage(1)
  packageAuthorizationItems = [{ kind: "mcp-oauth", componentId: "mcp:supabase", prerequisiteId: "mcp:supabase#oauth", serviceName: "supabase", label: "Supabase", authenticated: false, status: "needs_auth" }]
  const readiness = { auth: { kind: "needs_auth" }, connection: { kind: "not_applicable" }, loaded: "loaded" }
  projections = [{ v: 1, packageId: entry.id, scopeKey: "", revision: 1, observedAt: 0, installed: true, enabled: true, operation: { kind: "idle" }, readiness, components: [{ ...readiness, componentId: "mcp:supabase", kind: "mcp" }], observation: "current", display: { state: "needs_auth", actions: ["authorize"] }, displayName: "Supabase" }]
  mount("packages")
  await waitFor(() => expect(q(`[data-installed-package="${entry.id}"]`)).toBeInstanceOf(HTMLElement))
  openPackageManagement(entry.id, "connectors", undefined, "prompt_oauth")
  await waitFor(() => expect(q("[data-connector]")).toBeInstanceOf(HTMLElement))
  expect(q("[data-connector]")?.textContent).toContain("待登录")
  expect(q("[data-package-login]")?.textContent).toBe("去登录")
  expect(q("[data-stage-status]")).toBeNull()
  await waitFor(() => expect(q("[data-stage-oauth]")).toBeInstanceOf(HTMLElement))
  expect(q("[data-stage-oauth]")?.getAttribute("data-stage-phase")).toBe("intro")
  expect(calls.installPackage).toEqual([])
})

// #1994 R1 #12:安装后带出来的那一串 —— 存完密钥再看投影,另一个组件还缺授权就接着打开授权框。
test("#1994 after saving the install-time key the next missing OAuth step opens from the updated projection", async () => {
  reset()
  const entry = await realInstalledPackage(1)
  installedPackages[0]!.components.push({ componentId: "mcp:keyed", kind: "mcp", name: "keyed", required: true, desiredState: "enabled" })
  packageAuthorizationItems = [
    { kind: "secret", componentId: "mcp:keyed", prerequisiteId: "KEYED_TOKEN", serviceName: "keyed", label: "Keyed token", saved: false },
    { kind: "mcp-oauth", componentId: "mcp:supabase", prerequisiteId: "mcp:supabase#oauth", serviceName: "supabase", label: "Supabase", authenticated: false, status: "needs_auth" },
  ]
  const needsKey = { auth: { kind: "needs_api_key", missingKeys: [{ id: "KEYED_TOKEN", label: "Keyed token" }] }, connection: { kind: "not_applicable" }, loaded: "loaded" }
  const needsAuth = { auth: { kind: "needs_auth" }, connection: { kind: "not_applicable" }, loaded: "loaded" }
  const ready = { auth: { kind: "not_required" }, connection: { kind: "connected", toolCount: 2 }, loaded: "loaded" }
  const projection = (components: unknown[], readiness: unknown, display: unknown) => ({ v: 1, packageId: entry.id, scopeKey: "", revision: 1, observedAt: 0, installed: true, enabled: true, operation: { kind: "idle" }, readiness, components, observation: "current", display, displayName: "Supabase" })
  projections = [projection([{ ...needsKey, componentId: "mcp:keyed", kind: "mcp" }, { ...needsAuth, componentId: "mcp:supabase", kind: "mcp" }], needsKey, { state: "needs_config", actions: ["configure", "get_api_key"] })]
  projectionsAfterSave = [projection([{ ...ready, componentId: "mcp:keyed", kind: "mcp" }, { ...needsAuth, componentId: "mcp:supabase", kind: "mcp" }], needsAuth, { state: "needs_auth", actions: ["authorize"] })]
  mount("packages")
  await waitFor(() => expect(q(`[data-installed-package="${entry.id}"]`)).toBeInstanceOf(HTMLElement))
  openPackageManagement(entry.id, "connectors", undefined, "prompt_api_key")
  await waitFor(() => expect(q("[data-stage-api-key]")).toBeInstanceOf(HTMLElement))
  expect(q("[data-stage-oauth]")).toBeNull()
  const input = q<HTMLInputElement>("[data-stage-api-key] input")!
  input.value = "tok-123"
  input.dispatchEvent(new Event("input", { bubbles: true }))
  await waitFor(() => expect(q<HTMLButtonElement>("[data-stage-save]")?.disabled).toBe(false))
  q<HTMLButtonElement>("[data-stage-save]")!.click()
  await waitFor(() => expect(credentialSaves).toHaveLength(1))
  await waitFor(() => expect(q("[data-stage-oauth]")).toBeInstanceOf(HTMLElement))
  expect(q("[data-stage-api-key]")).toBeNull()
  expect(q("[data-stage-oauth]")?.getAttribute("data-stage-phase")).toBe("intro")
})

test("package management navigation survives a closed hub and a later reopen", async () => {
  reset()
  const entry = await realInstalledPackage(1)
  setExtHubOpen(false)
  const root = document.createElement("div")
  root.id = "root"
  root.className = "a-ui"
  document.body.append(root)
  disposals.push(render(() => createComponent(ExtensionHub, {
    server: ((info) => () => info)(serverInfoFor({ baseUrl: "http://127.0.0.1:4096", fetch: engine.fetch, auth: windowAuth })),
    open: extHubOpen,
    onClose: () => setExtHubOpen(false),
    directory: windowFolder,
  }), root))
  expect(q('[data-package-detail]')).toBeNull()
  openPackageManagement(entry.id)
  await waitFor(() => expect(q('[data-package-detail]')?.getAttribute("data-package-detail")).toBe(entry.id))
  // Esc 只退一层:先退出管理页;到了定制中心顶层再按 Esc 也不退回对话(离开走窄栏入口)。
  document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" }))
  await waitFor(() => expect(q('[data-package-detail]')).toBeNull())
  document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" }))
  await new Promise((resolve) => setTimeout(resolve, 50))
  expect(extHubOpen(), "顶层 Esc 把定制中心关回了对话").toBe(true)
  setExtHubOpen(false)
  expect(q('[data-package-detail]')).toBeNull()
  openPackageManagement(entry.id)
  await waitFor(() => expect(q('[data-package-detail]')?.getAttribute("data-package-detail")).toBe(entry.id))
  expect(calls.installPackage).toEqual([])
  expect(calls.packageState).toEqual([])
})


// ── [#1908] 定制中心回到外壳主区:页签跟侧栏走、导航重置管理页、左栏读同一份已安装投影 ─────────────────────────

test("#1908 主区页签只在侧栏收起时出现;侧栏展开时由左栏分类切换", async () => {
  reset()
  mount()
  await waitFor(() => expect(qa(".codepuppy-ext-tab")).toHaveLength(4))
  setSidebarCollapsed(false)
  await waitFor(() => expect(html(q(".codepuppy-ext-tabs"))).toBeNull())
  expect(qa(".codepuppy-ext-tab")).toHaveLength(0)
  // 页面本身还在:分组照常渲染,只是没有第二套分类入口。
  expect(q("[data-group='bundles']")).toBeInstanceOf(HTMLElement)
  setSidebarCollapsed(true)
  await waitFor(() => expect(qa(".codepuppy-ext-tab")).toHaveLength(4))
})

test("#1908 F03 每一次进入或切换分类都离开旧的管理页:换分类回到列表,再次指向某个包就停在那个包与指定分类", async () => {
  reset()
  const entry = await realInstalledPackage(1)
  mount("connectors")
  openPackageManagement(entry.id)
  await waitFor(() => expect(q("[data-package-detail]")?.getAttribute("data-package-detail")).toBe(entry.id))
  setHubSection("skills")
  await waitFor(() => expect(html(q("[data-package-detail]"))).toBeNull())
  expect(q('[data-tab="skills"]')?.hasAttribute("data-active")).toBe(true)
  openPackageManagement(entry.id, "skills")
  await waitFor(() => expect(q("[data-package-detail]")?.getAttribute("data-package-detail")).toBe(entry.id))
  // #2000:管理页没有页签条,分类读状态本身。
  expect(hubSection()).toBe("skills")
  openExtHubAt("agents")
  await waitFor(() => expect(html(q("[data-package-detail]"))).toBeNull())
  expect(q('[data-tab="agents"]')?.hasAttribute("data-active")).toBe(true)
  expect(calls.installPackage).toEqual([])
})

test("#1908 F06 / #1973 左栏「已安装」只列包的显示名与独立条目,不列别的项目的包;跟着当前项目与安装变化重读;点包打开管理页、焦点落在标题", async () => {
  reset()
  const entry = await realInstalledPackage(1)
  const HASH = "0123456789abcdef0123456789abcdef"
  const label = "Supabase 工具包"
  installedPackages = [
    { ...installedPackages[0]!, displayName: label },
    {
      packageId: "package:elsewhere", installedGraphDigest: "sha256:" + "d".repeat(64), displayName: "Elsewhere Pack", rootComponentName: "elsewhere-mcp",
      version: null, origin: "catalog", desiredState: "enabled",
      components: [{ componentId: "mcp:elsewhere-mcp", kind: "mcp", name: "elsewhere-mcp", required: true, desiredState: "enabled" }],
      effect: { kind: "project", projectPath: "/work/other", projectPathHash: "h-other" },
    },
  ]
  receipts.push(receipt("bundle:" + HASH, HASH, "bundle"), receipt("mcp:git", "git", "mcp"))
  const dirs: Array<string | undefined> = []
  const previous = { listInstalls: window.api.ext.listInstalls }
  Object.assign(window.api.ext, {
    listInstalls: async (projectDir?: string) => {
      dirs.push(projectDir)
      return { global: receipts, project: projectReceipts, warnings: [] }
    },
  })
  try {
    mount("connectors")
    const { ExtensionsSidebar } = await import("../src/renderer/features/extensions/index")
    const [projectDir, setProjectDir] = createSignal<string | undefined>("/work/app")
    const side = document.createElement("div")
    side.id = "sidebar-host"
    document.body.append(side)
    disposals.push(render(() => createComponent(ExtensionsSidebar, { get projectDir() { return projectDir() }, get directory() { return projectDir() }, onSearch: () => {} }), side))
    const installedNames = () => qa('#sidebar-host section[aria-label="已安装扩展包"] .cs-item .cs-hit > .lbl').map((node) => node.textContent)

    await waitFor(() => expect(installedNames()).toEqual(["git", label]))
    expect(installedNames().join(" ")).not.toContain(HASH)
    // 包内组件由包那一条代表,不单列。
    expect(installedNames()).not.toContain("supabase")
    expect(dirs).toContain("/work/app")

    // 换到另一个项目:左栏按新目录重读,那个项目的包出现。
    setProjectDir("/work/other")
    await waitFor(() => expect(installedNames()).toEqual(["Elsewhere Pack", "git", label]))
    expect(dirs).toContain("/work/other")
    setProjectDir("/work/app")
    await waitFor(() => expect(installedNames()).toEqual(["git", label]))

    // 别处装了新东西(main 发 hub-view-changed):左栏自己重读,不用切分类。
    installedPackages = [
      ...installedPackages,
      {
        packageId: "package:later", installedGraphDigest: "sha256:" + "e".repeat(64), displayName: "Later Pack", rootComponentName: "later-mcp",
        version: null, origin: "catalog", desiredState: "enabled",
        components: [{ componentId: "mcp:later-mcp", kind: "mcp", name: "later-mcp", required: true, desiredState: "enabled" }],
      },
    ]
    for (const listener of hubListeners) listener()
    await waitFor(() => expect(installedNames()).toEqual(["git", "Later Pack", label]))

    // 点包:主区打开这个包的管理页,焦点落在管理页标题上(键盘与读屏从这里开始)。
    const item = qa('#sidebar-host section[aria-label="已安装扩展包"] .cs-item').find((node) => node.querySelector(".lbl")?.textContent === label)
    click(item?.querySelector(".cs-hit") ?? null)
    await waitFor(() => expect(q("[data-package-detail]")?.getAttribute("data-package-detail")).toBe(entry.id))
    await waitFor(() => expect((document.activeElement as HTMLElement | null)?.hasAttribute("data-manage-heading")).toBe(true))
    expect(document.activeElement?.textContent).toBe(label)
    expect(calls.installPackage).toEqual([])
  } finally {
    Object.assign(window.api.ext, previous)
  }
})

test("#1908 换分类(左栏、⌘K、「查看」)清掉本页搜索、离开详情页,不停在旧的搜索结果上(0.3.7 r2:频道没有「推荐 / 系统」分段)", async () => {
  reset()
  mount("skills")
  await waitFor(() => expect(q(".codepuppy-ext-pagehd")).toBeInstanceOf(HTMLElement))
  setHubSection("agents")
  await waitFor(() => expect(q<HTMLInputElement>(".codepuppy-ext-pagehd input[type='search']")?.placeholder).toBe(zh["codepuppy.ext.searchAgents"]))
  expect(html(q("[data-segment]"))).toBeNull()

  const { createPluginSources } = await import("../src/main/plugin-sources")
  const { fixtureFetch } = await import("../test-fixtures/plugin-helper/source-fetch")
  const answer = await createPluginSources({ catalog: async () => [], fetch: fixtureFetch }).searchSources("context7")
  const previous = { sourcesSearch: window.api.ext.sourcesSearch }
  Object.assign(window.api.ext, { sourcesSearch: async () => answer })
  try {
    const input = q<HTMLInputElement>('input[type="search"]')!
    input.value = "context7"
    input.dispatchEvent(new Event("input", { bubbles: true }))
    await waitFor(() => expect(q("[data-source-candidate]")).not.toBeNull())
    // 侧栏展开时主区没有页签:换分类只能经左栏(setHubSection),它得把搜索一起清掉。
    setHubSection("connectors")
    await waitFor(() => expect(html(q("[data-source-candidate]"))).toBeNull())
    expect(q<HTMLInputElement>('input[type="search"]')!.value).toBe("")
    expect(q<HTMLInputElement>('input[type="search"]')!.placeholder).toBe(zh["codepuppy.ext.searchConnectors"])
    expect(q("[data-group='bundles']")).toBeInstanceOf(HTMLElement)
  } finally {
    Object.assign(window.api.ext, previous)
  }
})

test("#1908 同一个包装在全局与本项目:openPackageManagement 与左栏按作用域打开对的那一份", async () => {
  reset()
  pathname = hrefFor.directory("/work/app")
  const dual = (effect?: InstalledPackageV1["effect"]): InstalledPackageV1 => ({
    packageId: "mine:dual", installedGraphDigest: "sha256:" + "f".repeat(64), displayName: "Dual", rootComponentName: "dual",
    version: "1.0.0", origin: "created", desiredState: "enabled", source: { kind: "created" },
    ...(effect ? { effect } : {}),
    components: [{ componentId: "user:dual", kind: "skill", name: "dual", required: true, desiredState: "enabled" }],
  })
  installedPackages = [dual(), dual({ kind: "project", projectPath: "/work/app", projectPathHash: "a".repeat(64) })]
  receipts = [receipt("user:dual", "dual", "skill")]
  projectReceipts = [{ ...receipt("user:dual", "dual", "skill"), scope: "project" }]
  mount("skills")
  const detailText = () => q(".codepuppy-ext-detail")?.textContent ?? ""

  openPackageManagement("mine:dual", "skills", { kind: "project", projectPath: "/work/app" })
  await waitFor(() => expect(detailText()).toContain("生效范围"))
  expect(detailText()).toContain("仅当前项目")
  openPackageManagement("mine:dual", "skills", { kind: "global" })
  await waitFor(() => expect(detailText()).toContain("我的所有项目"))
  expect(detailText()).not.toContain("仅当前项目")

  // 左栏两条同名:带「本项目」的那条打开项目那一份。
  const { ExtensionsSidebar } = await import("../src/renderer/features/extensions/index")
  const side = document.createElement("div")
  side.id = "sidebar-host"
  document.body.append(side)
  disposals.push(render(() => createComponent(ExtensionsSidebar, { projectDir: "/work/app", directory: "/work/app", onSearch: () => {} }), side))
  const rows = () => qa('#sidebar-host section[aria-label="已安装扩展包"] .cs-item')
  await waitFor(() => expect(rows().map((row) => row.querySelector(".lbl")?.textContent)).toEqual(["Dual", "Dual"]))
  const projectRow = rows().find((row) => row.querySelector(".meta")?.textContent === "本项目")
  click(projectRow?.querySelector(".cs-hit") ?? null)
  await waitFor(() => expect(detailText()).toContain("仅当前项目"))
})

test("#1908 先定好分区与目标再打开定制中心:它一打开就在目标那一页(不先在旧分区开一下)", () => {
  reset()
  setExtHubOpen(false)
  setHubSection("connectors")
  const opened: string[] = []
  const dispose = createRoot((done: () => void) => {
    createEffect(() => {
      if (extHubOpen()) opened.push(hubSection())
    })
    return done
  })
  try {
    openPackageManagement("package:any", "skills")
    expect(opened).toEqual(["skills"])
    setExtHubOpen(false)
    opened.length = 0
    openExtHubAt("agents")
    expect(opened).toEqual(["agents"])
  } finally {
    dispose()
    setExtHubOpen(false)
  }
})

test("#1908 指向的包已不在:不停在管理页;之后从列表里点开别的包,焦点不被旧的指向抢到标题上", async () => {
  reset()
  const entry = await realInstalledPackage(1)
  mount("packages")
  await waitFor(() => expect(q(`[data-installed-package="${entry.id}"]`)).toBeInstanceOf(HTMLElement))
  openPackageManagement("package:removed", "packages")
  await flush()
  await flush()
  expect(html(q("[data-package-detail]"))).toBeNull()

  await waitFor(() => expect(q(`[data-installed-package="${entry.id}"]`)).toBeInstanceOf(HTMLElement))
  click(q(`[data-installed-package="${entry.id}"] [data-more]`))
  await waitFor(() => expect(q('[data-menu-item="manage"]')).toBeInstanceOf(HTMLElement))
  click(q('[data-menu-item="manage"]'))
  await waitFor(() => expect(q("[data-package-detail]")?.getAttribute("data-package-detail")).toBe(entry.id))
  await flush()
  expect((document.activeElement as HTMLElement | null)?.hasAttribute("data-manage-heading") ?? false).toBe(false)
})

test("official credential dialogs reuse DSN and PAT help and report credential save failures with 重试", async () => {
  for (const [name, variable, help] of [["dbhub-readonly", "DSN", "codepuppy.ext.officialSqliteDsn"], ["github-official", "GITHUB_PERSONAL_ACCESS_TOKEN", "codepuppy.ext.officialGithubPat"]] as const) {
    reset()
    const entry = catalogFixture().usable.find(item => item.manifest.id === `package:${name}`)!.manifest
    // Actual bundled catalog entry; only the renderer IPC read model is constructed here.
    installedPackages = [{ packageId: entry.id, installedGraphDigest: "sha256:" + "a".repeat(64), displayName: entry.presentation!.displayName!, rootComponentName: name, version: entry.version ?? null, origin: "catalog", desiredState: "enabled", components: entry.entries.map((component) => ({ componentId: component.id, kind: "mcp", name, required: true, desiredState: "enabled" })) }]
    receipts = [receipt(entry.entries[0]!.id, name, "mcp")]
    packageAuthorizationItems = [{ kind: "secret", componentId: entry.entries[0]!.id, prerequisiteId: variable, serviceName: name, label: variable, saved: false }]
    credentialFailure = "io"
    // 投影说缺这一把密钥:管理页顶上的「密钥 未填写」那一行给「填写密钥」,打开的是同一个密钥框。
    const missing = { auth: { kind: "needs_api_key", missingKeys: [{ id: variable, label: variable }] }, connection: { kind: "not_applicable" }, loaded: "loaded" }
    projections = [{ ...statusOf(entry.id, "needs_config", { actions: ["configure"], components: [{ ...missing, componentId: entry.entries[0]!.id, kind: "mcp", name }] }), readiness: missing }]
    mount()
    await managePackage(entry.id)
    click(q("[data-connector] [data-package-secret]"))
    await waitFor(() => expect(q('[data-stage-api-key] input[type="password"]')).toBeInstanceOf(HTMLInputElement))
    expect(q(".ui-dialog")?.textContent).toContain(zh[help])
    const input = q<HTMLInputElement>('[data-stage-api-key] input[type="password"]')!
    input.value = "invalid-local-credential-r4"
    input.dispatchEvent(new Event("input", { bubbles: true }))
    await flush()
    click(q("[data-stage-save]"))
    await waitFor(() => expect(q('[data-stage-api-key] [role="alert"]')?.textContent).toContain("没有保存成功，请重试。"))
    expect(q("[data-stage-retry]")?.textContent).toBe("重试")
    expect(q(".ui-dialog")?.textContent).not.toContain(zh["codepuppy.ext.mcpAuthFailed"])
    expect(document.body.innerHTML).not.toContain("invalid-local-credential-r4")
    expect(installedPackages[0]?.packageId).toBe(entry.id)
  }
})

test.each([undefined, { kind: "project" as const, projectPath: "/project/alpha", projectPathHash: "a".repeat(64) }])("installed package management displays its effective scope: %j", async (effect) => {
  reset()
  installedPackages = [{
    packageId: "mine:scope-display", installedGraphDigest: "sha256:" + "b".repeat(64),
    displayName: "Scope display", rootComponentName: "scope-display", version: "1.0.0",
    origin: "created", desiredState: "enabled", source: { kind: "created" },
    ...(effect ? { effect } : {}),
    components: [{ componentId: "user:scope-display", kind: "skill", name: "scope-display", required: true, desiredState: "enabled" }],
  }]
  receipts = [receipt("user:scope-display", "scope-display", "skill")]
  // 扩展包频道只列全局包与当前项目的包。
  if (effect) pathname = hrefFor.directory(effect.projectPath)
  mount("packages")
  await waitFor(() => expect(q('[data-installed-package="mine:scope-display"]')).toBeInstanceOf(HTMLElement))
  click(q('[data-installed-package="mine:scope-display"] [data-more]'))
  await waitFor(() => expect(q('[data-menu-item="manage"]')).toBeInstanceOf(HTMLElement))
  click(q('[data-menu-item="manage"]'))
  await waitFor(() => expect(q(".codepuppy-ext-detail")?.textContent).toContain("生效范围"))
  expect(q(".codepuppy-ext-detail")?.textContent).toContain(effect ? "仅当前项目" : "我的所有项目")
})

test("D4 factory plugin helper has its shipped name and purpose without an install or switch", async () => {
  reset()
  factorySkillIds = ["plugin-helper"]
  mount("skills")
  await waitFor(() => expect(q('[data-factory-skill="plugin-helper"]')).toBeInstanceOf(HTMLElement))
  const row = q('[data-factory-skill="plugin-helper"]')!
  expect(q("b", row)?.textContent).toBe("插件助手")
  expect(q(".codepuppy-ext-kit-desc", row)?.textContent).toBe("查找并安装插件和 MCP")
  expect(q("[data-more], button, input", row)).toBeNull()
  expect(q('[data-installed-package]')).toBeNull()
  expect(calls.installCatalog).toEqual([])
  expect(calls.installPackage).toEqual([])
  expect(calls.packageState).toEqual([])
})

test("D4 created source stays My plugin through its package row, management and whole removal", async () => {
  reset()
  // This is our renderer read model; source, rather than an ID prefix or name, owns provenance.
  const packageId = "package:photoshop-report"
  installedPackages = [{
    packageId, installedGraphDigest: "sha256:" + "c".repeat(64),
    displayName: "PSD report", rootComponentName: "photoshop-report", version: "1.0.0",
    origin: "created", desiredState: "enabled", source: { kind: "created" },
    components: [{ componentId: "user:photoshop-report", kind: "skill", name: "photoshop-report", required: true, desiredState: "enabled" }],
  }]
  receipts = [receipt("user:photoshop-report", "photoshop-report", "skill")]
  mount("packages")
  await waitFor(() => expect(q('[data-installed-package]')?.textContent).toContain("我的插件"))
  expect(q('[data-installed-package]')?.textContent).not.toContain("官方")
  await managePackage(packageId)
  expect(q('[data-package-detail]')?.textContent).toContain("我的插件")
  expect(q('[data-package-detail]')?.textContent).not.toContain("官方")
  click(q('[data-package-detail] [data-more]'))
  click(q('[data-menu-item="remove-package"]'))
  await waitFor(() => expect(calls.packageRemove).toEqual([packageId]))
  await waitFor(() => expect(q('[data-installed-package]')).toBeNull())
  expect(calls.uninstall).toEqual([])
})

test("BC1 the one Hub search input reaches sources and its plus reaches the single install entry",async()=>{
 reset();mount()
 const {createPluginSources}=await import("../src/main/plugin-sources")
 const {fixtureFetch}=await import("../test-fixtures/plugin-helper/source-fetch")
 const answer=await createPluginSources({catalog:async()=>[],fetch:fixtureFetch}).searchSources("context7")
 const calls:unknown[]=[]
 Object.assign(window.api.ext,{sourcesSearch:async(query:string)=>{calls.push(["search",query]);return answer},installFromSource:async(request:unknown)=>{calls.push(["install",request]);return {ok:true,packageId:"claude:context7",displayName:"context7",source:{kind:"marketplace",ecosystem:"claude",repository:"anthropics/claude-plugins-official",commit:"b5b01ac4",path:"external_plugins/context7",entryName:"context7"},installed:[],notRunning:[]}}})
 const input=q<HTMLInputElement>('input[type="search"]')!
 expect(input.placeholder).toBe("搜索连接器")
 input.value="context7";input.dispatchEvent(new Event("input",{bubbles:true}))
 await waitFor(()=>expect(q("[data-source-candidate]" )).not.toBeNull())
 expect(qa('input[type="search"]')).toHaveLength(1)
 click(q("[data-source-candidate] button"))
 await waitFor(()=>expect(calls.filter((call)=>Array.isArray(call)&&call[0]==="install")).toHaveLength(1))
 expect(calls).toMatchObject([["search","context7"],["install",{source:{kind:"candidate",candidateId:answer.candidates[0]!.id},effect:{kind:"all-projects"},via:"hub"}]])
 expect(q('[role="dialog"]')).toBeNull()
 expect(qa('[data-group="installed"]')).toHaveLength(0)
})


test("BC2b folder menu installs the main-minted whole package without an install confirmation",async()=>{
 reset();mount("skills")
 const {createPluginSources}=await import("../src/main/plugin-sources")
 const {captureFixture}=await import("../test-fixtures/plugin-helper/fixture")
 const sources=createPluginSources({catalog:async()=>[]})
 const prepared=await sources.prepareCapture(await captureFixture("plugins/frontend-design"))
 expect(prepared.kind).toBe("package")
 const wire:unknown[]=[]
 const previous={preparePluginSource:window.api.ext.preparePluginSource,installFromSource:window.api.ext.installFromSource}
 Object.assign(window.api.ext,{preparePluginSource:async(input:unknown)=>{wire.push(input);return {ok:true,prepared}},installFromSource:async(input:unknown)=>{wire.push(input);return {ok:true,packageId:"local:frontend-design",displayName:"frontend-design",source:{kind:"local-folder",path:"/Users/me/plugins/local"},installed:[],notRunning:[]}}})
 try{
  await openMenu(q("[data-more='add']"));click(q("[data-menu-item='folder']"))
  await waitFor(()=>expect(wire).toHaveLength(2))
  expect(wire).toMatchObject([{kind:"folder"},{source:{kind:"candidate",candidateId:prepared.kind==="package"?prepared.candidateId:""},effect:{kind:"all-projects"},via:"hub"}])
  expect(q('[role="dialog"]')).toBeNull()
  expect(q('[data-local-package-preview]')).toBeNull()
  expect(calls.importSkillFolder).toBe(0)
 }finally{Object.assign(window.api.ext,previous)}
})

test("BC2b Git market shows real per-entry source rows and installs only the clicked main ID",async()=>{
 reset();mount()
 const {createPluginSources}=await import("../src/main/plugin-sources")
 const {fixtureFetch}=await import("../test-fixtures/plugin-helper/source-fetch")
 const sources=createPluginSources({catalog:async()=>[],fetch:fixtureFetch})
 const prepared=await sources.prepareCapture(await sources.captureGit("https://github.com/anthropics/claude-plugins-official","refs/heads/main"))
 if(prepared.kind!=="marketplace")throw Error("real fixture is not a marketplace")
 const selected=prepared.entries.find(entry=>entry.displayName==="context7")!
 const wire:unknown[]=[]
 const previous={preparePluginSource:window.api.ext.preparePluginSource,installFromSource:window.api.ext.installFromSource}
 Object.assign(window.api.ext,{preparePluginSource:async(input:unknown)=>{wire.push(input);return {ok:true,prepared}},installFromSource:async(input:unknown)=>{wire.push(input);return {ok:true,packageId:"claude:context7",displayName:"context7",source:{kind:"marketplace",ecosystem:"claude"},installed:[],notRunning:[]}}})
 try{
  await openMenu(q("[data-more='add']"));click(q("[data-menu-item='git']"))
  const input=q<HTMLInputElement>('[role="dialog"] input')!;input.value="https://github.com/anthropics/claude-plugins-official";input.dispatchEvent(new Event("input",{bubbles:true}))
  click(qa('[role="dialog"] .a-dialog-footer button')[1]!)
  await waitFor(()=>expect(qa("[data-source-candidate]")).toHaveLength(prepared.entries.length))
  expect(wire).toEqual([{kind:"git",url:input.value}])
  expect(qa('[role="dialog"] button').some(button=>button.textContent?.includes("全部安装"))).toBe(false)
  expect(q(`[data-source-candidate="${selected.id}"]`)?.textContent).toContain("Claude 插件市场")
  click(q(`[data-source-candidate="${selected.id}"] button`))
  await waitFor(()=>expect(wire).toHaveLength(2))
  expect(wire[1]).toMatchObject({source:{kind:"candidate",candidateId:selected.id},effect:{kind:"all-projects"},via:"hub"})
 }finally{Object.assign(window.api.ext,previous)}
})

test("R14 B6 Git import failure shows the localised copy and the reason the source reported", async () => {
 reset();mount()
 const previous=window.api.ext.preparePluginSource
 Object.assign(window.api.ext,{preparePluginSource:async()=>({ok:false,detail:"RAW_MAIN_GIT_FAILURE"})})
 try{
  await openMenu(q("[data-more='add']"));click(q("[data-menu-item='git']"))
  const input=q<HTMLInputElement>('[role="dialog"] input')!;input.value="https://gitlab.com/anthropics/claude-plugins-official";input.dispatchEvent(new Event("input",{bubbles:true}))
  click(qa('[role="dialog"] .a-dialog-footer button')[1]!)
  await waitFor(()=>expect(document.body.textContent).toContain("未能读取 Git 插件来源"))
  expect(document.body.textContent).toContain("原因：RAW_MAIN_GIT_FAILURE")
 }finally{Object.assign(window.api.ext,{preparePluginSource:previous})}
})

// I-07:来源读到了、安装却失败 —— 照样说出安装器报的原因,不只一句「未能安装,请重试」。
test("I-07 a Git import whose install fails shows the reason the installer reported", async () => {
 reset();mount()
 const previous={preparePluginSource:window.api.ext.preparePluginSource,installFromSource:window.api.ext.installFromSource}
 const prepared={kind:"package",candidateId:"cand_i07",displayName:"context7"}
 const failures=[async()=>({ok:false,code:"source-unreachable",detail:"Source returned HTTP 503"}),async()=>{throw new Error("Error invoking remote method 'ext-install-from-source': Error: disk is full")}]
 try{
  for(const [index,install] of failures.entries()){
   Object.assign(window.api.ext,{preparePluginSource:async()=>({ok:true,prepared}),installFromSource:install})
   if(index===0){await openMenu(q("[data-more='add']"));click(q("[data-menu-item='git']"))}
   const input=q<HTMLInputElement>('[role="dialog"] input')!;input.value="anthropics/claude-plugins-official";input.dispatchEvent(new Event("input",{bubbles:true}))
   click(qa('[role="dialog"] .a-dialog-footer button')[1]!)
   await waitFor(()=>expect(q('[role="dialog"]')?.textContent).toContain(index===0?"原因：Source returned HTTP 503":"原因：disk is full"))
  }
 }finally{Object.assign(window.api.ext,previous)}
})

test("R14 B12 a non-search catalog plus installs directly without the unreviewed default-off wall", async () => {
 reset();mount("connectors")
 await waitFor(()=>expect(q('[data-entry="mcp:fetch"] button')).toBeInstanceOf(HTMLButtonElement))
 click(q('[data-entry="mcp:fetch"] button'))
 await waitFor(()=>{
  expect(document.body.textContent).not.toContain("未经审核，装好后默认关闭")
  expect(q('[role="dialog"]')).toBeNull()
  expect(calls.installPackage).toEqual(["mcp:fetch"])
 })
 expect(calls.installCatalog).toEqual([])
})


test("review B7 one search finds own agents and local/created/Git packages across tabs", async () => {
  reset()
  await realInstalledPackage(0)
  const original = installedPackages[0]!
  installedPackages = [
    { ...original, packageId: "local:github", origin: "imported", source: { kind: "local-folder", path: "/Users/me/plugins/local" } },
    { ...original, packageId: "mine:github", origin: "created", source: { kind: "created" } },
    { ...original, packageId: "local:git-github", origin: "imported", source: { kind: "git", repository: "https://github.com/acme/plugin", commit: "a".repeat(40), path: "" } },
  ]
  const previous = window.api.ext.sourcesSearch
  // main's real shape for a search no source matched: all five sources settled ok, zero candidates (B5: no-match needs all five).
  const { PLUGIN_SOURCE_ORDER } = await import("../../ext/host/shared/plugin-install")
  Object.assign(window.api.ext, { sourcesSearch: async (query: string) => ({ searchId: "local-search", query, sources: PLUGIN_SOURCE_ORDER.map((source) => ({ source, status: "ok" as const, matched: 0, skipped: 0 })), candidates: [] }) })
  try {
    mount("skills")
    const input = q<HTMLInputElement>('input[type="search"]')!
    const search = (query: string) => { input.value = query; input.dispatchEvent(new Event("input", { bubbles: true })) }
    search("GitHub")
    await waitFor(() => expect(qa('[data-installed-package]')).toHaveLength(3))
    expect(q('[data-installed-package="local:github"]')?.textContent).toContain("本地文件夹")
    expect(q('[data-installed-package="mine:github"]')?.textContent).toContain("我的插件")
    expect(q('[data-installed-package="local:git-github"]')?.textContent).toContain("Git 仓库")
    expect(document.body.textContent).not.toContain(zh["codepuppy.ext.sourceNoMatches"])
    search("docs-writer")
    await waitFor(() => expect(document.body.textContent).toContain("docs-writer"))
    expect(qa('[data-installed-package]')).toHaveLength(0)
    expect(document.body.textContent).not.toContain(zh["codepuppy.ext.sourceNoMatches"])
    search("no-local-result")
    await Bun.sleep(300) // The production source query is debounced by 250 ms.
    await waitFor(() => expect(document.body.textContent).toContain(zh["codepuppy.ext.sourceNoMatches"]))
    expect(document.body.textContent).not.toContain("docs-writer")
    expect(calls.installPackage).toEqual([])
  } finally { Object.assign(window.api.ext, { sourcesSearch: previous }) }
})

// #2000(Gemini UX-14):「检查更新」与「全部更新」读同一份结果 —— 查出有新版的包让「全部更新」出现并更新它;
// 单行「⋯ → 检查更新」在那一行上原地写「正在检查更新」,查完换成结果。
test("#2000 a package found behind by 检查更新 shows 全部更新, which updates it; a row's own check shows progress in place", async () => {
  reset()
  await realInstalledPackage(0)
  const original = installedPackages[0]!
  installedPackages = [{ ...original, packageId: "local:github", origin: "imported", source: { kind: "git", repository: "https://github.com/acme/plug", commit: "a".repeat(40), path: "" } }]
  const previous = { check: window.api.ext.checkPackageUpdates, install: window.api.ext.installFromSource, preflight: window.api.ext.preflightPackageSource }
  const wire: unknown[] = []
  let answer!: () => void
  Object.assign(window.api.ext, {
    preflightPackageSource: async () => [],
    checkPackageUpdates: async () => {
      await new Promise<void>((resolve) => (answer = resolve))
      return [{ packageId: "local:github", status: "available", installed: "aaaaaaaaaaaa", latest: "bbbbbbbbbbbb", upgrade: { kind: "candidate", candidateId: "cand_newer" } }]
    },
    installFromSource: async (input: unknown) => { wire.push(input); return { ok: true, packageId: "local:github", displayName: "github", source: { kind: "local-folder", path: "/Users/me/plugins/local" }, installed: [], notRunning: [] } },
  })
  const updateAll = () => q(".codepuppy-ext-pagehd [data-update-all]")
  try {
    mount()
    const row = () => q('[data-installed-package="local:github"]')
    await waitFor(() => expect(row()).toBeTruthy())
    expect(updateAll()).toBeNull()
    click(q("[data-more]", row()!))
    await waitFor(() => expect(q('[data-menu-item="check-update"]')).toBeInstanceOf(HTMLElement))
    click(q('[data-menu-item="check-update"]'))
    await waitFor(() => expect(q("[data-status-word]", row()!)?.textContent).toBe("正在检查更新"))
    answer()
    await waitFor(() => expect(q('[data-package-upgrade="local:github"]')).toBeInstanceOf(HTMLElement))
    expect(q("[data-status-word]", row()!)?.textContent).not.toBe("正在检查更新")
    await waitFor(() => expect(updateAll()).toBeInstanceOf(HTMLElement))
    click(updateAll())
    await waitFor(() => expect(wire).toHaveLength(1))
    expect(wire[0]).toMatchObject({ source: { kind: "candidate", candidateId: "cand_newer" } })
    await waitFor(() => expect(updateAll()).toBeNull())
  } finally { Object.assign(window.api.ext, { checkPackageUpdates: previous.check, installFromSource: previous.install, preflightPackageSource: previous.preflight }) }
})

test("I-07 checking for updates marks the package that is behind, and its one-click update installs the newer source", async () => {
  reset()
  await realInstalledPackage(0)
  const original = installedPackages[0]!
  installedPackages = [{ ...original, packageId: "local:github", origin: "imported", source: { kind: "git", repository: "https://github.com/acme/plug", commit: "a".repeat(40), path: "" } }]
  const previous = { check: window.api.ext.checkPackageUpdates, install: window.api.ext.installFromSource, preflight: window.api.ext.preflightPackageSource }
  const wire: unknown[] = []
  const preflighted: string[] = []
  Object.assign(window.api.ext, {
    preflightPackageSource: async (candidateId: string) => { preflighted.push(candidateId); return ["docker"] },
    checkPackageUpdates: async () => [{ packageId: "local:github", status: "available", installed: "aaaaaaaaaaaa", latest: "bbbbbbbbbbbb", upgrade: { kind: "candidate", candidateId: "cand_newer" } }],
    installFromSource: async (input: unknown) => { wire.push(input); return { ok: true, packageId: "local:github", displayName: "github", source: { kind: "local-folder", path: "/Users/me/plugins/local" }, installed: [], notRunning: [] } },
  })
  try {
    mount()
    mountToasts()
    await waitFor(() => expect(q('[data-installed-package="local:github"]')).toBeTruthy())
    expect(q("[data-package-upgrade]")).toBeNull()
    click(q("[data-check-updates]")!)
    await waitFor(() => expect(q('[data-package-upgrade="local:github"]')?.textContent).toContain("bbbbbbbbbbbb"))
    click(q('[data-package-upgrade="local:github"]')!)
    await waitFor(() => expect(wire).toHaveLength(1))
    expect(wire[0]).toMatchObject({ source: { kind: "candidate", candidateId: "cand_newer" }, effect: { kind: "all-projects" }, via: "hub" })
    await waitFor(() => expect(q("[data-package-upgrade]")).toBeNull())
    // A program the package starts that this computer lacks is said before the install, which still goes ahead.
    expect(preflighted).toEqual(["cand_newer"])
    expect(document.body.textContent).toContain("这台电脑上没找到 docker")
  } finally { Object.assign(window.api.ext, { checkPackageUpdates: previous.check, installFromSource: previous.install, preflightPackageSource: previous.preflight }) }
})

test("I-07 a catalog package that is behind updates through the catalog install, and a package whose source cannot be reached shows no update", async () => {
  reset()
  await realInstalledPackage(0)
  const original = installedPackages[0]!
  installedPackages = [
    { ...original, packageId: "package:behind", source: { kind: "catalog" } },
    { ...original, packageId: "local:offline", origin: "imported", source: { kind: "local-folder", path: "/Users/me/plugins/offline" } },
  ]
  const previous = window.api.ext.checkPackageUpdates
  Object.assign(window.api.ext, { checkPackageUpdates: async () => [
    { packageId: "package:behind", status: "available", installed: "1.0.0", latest: "1.1.0", upgrade: { kind: "catalog", catalogId: "package:behind" } },
    { packageId: "local:offline", status: "unknown", reason: "unreachable" },
  ] })
  try {
    mount()
    await waitFor(() => expect(qa("[data-installed-package]")).toHaveLength(2))
    click(q("[data-check-updates]")!)
    await waitFor(() => expect(q('[data-package-upgrade="package:behind"]')?.textContent).toContain("1.1.0"))
    expect(q('[data-package-upgrade="local:offline"]')).toBeNull()
    click(q('[data-package-upgrade="package:behind"]')!)
    await waitFor(() => expect(calls.installPackage).toEqual(["package:behind"]))
  } finally { Object.assign(window.api.ext, { checkPackageUpdates: previous }) }
})

// DESIGN-v033-plugins-preview-office §4.7:目录里已经没有这个包,检查结果说「目录里已下架」,不说「已是最新」。
test("I-07 a package the catalog no longer lists is reported as delisted, not as up to date", async () => {
  reset()
  await realInstalledPackage(0)
  const original = installedPackages[0]!
  installedPackages = [{ ...original, packageId: "package:delisted", source: { kind: "catalog" } }]
  const previous = window.api.ext.checkPackageUpdates
  Object.assign(window.api.ext, { checkPackageUpdates: async () => [{ packageId: "package:delisted", status: "unknown", reason: "not-listed" }] })
  try {
    mount()
    mountToasts()
    await waitFor(() => expect(q('[data-installed-package="package:delisted"]')).toBeTruthy())
    click(q("[data-check-updates]")!)
    await waitFor(() => expect(document.body.textContent).toContain("目录里已下架"))
    expect(document.body.textContent).not.toContain("已是最新")
    expect(q('[data-package-upgrade="package:delisted"]')).toBeNull()
  } finally { Object.assign(window.api.ext, { checkPackageUpdates: previous }) }
})

// §4.7:目录渠道装的包,来源一栏仍是目录;它在目录之外的上游来源另起一行,只用于展示。
test("an installed catalog package shows its upstream origin on its own row; a package without one shows no such row", async () => {
  reset()
  await realInstalledPackage(0)
  const original = installedPackages[0]!
  installedPackages = [
    { ...original, packageId: "package:upstream", source: { kind: "catalog" }, upstreamOrigin: { kind: "marketplace", ecosystem: "claude", repository: "anthropics/claude-plugins-official", commit: "b5b01ac4", path: "external_plugins/github", entryName: "github" } },
    { ...original, packageId: "package:plain", source: { kind: "catalog" } },
  ]
  mount()
  await waitFor(() => expect(qa("[data-installed-package]")).toHaveLength(2))
  openPackageManagement("package:upstream")
  await waitFor(() => expect(q('[data-package-detail]')?.getAttribute("data-package-detail")).toBe("package:upstream"))
  await openSettingsTab()
  await waitFor(() => expect(q("[data-package-upstream]")?.textContent).toContain("anthropics/claude-plugins-official · b5b01ac4 · external_plugins/github"))
  openPackageManagement("package:plain")
  await waitFor(() => expect(q('[data-package-detail]')?.getAttribute("data-package-detail")).toBe("package:plain"))
  await openSettingsTab()
  expect(q("[data-package-upstream]")).toBeNull()
})

// ── D6 片 6b(活稿 #hub-native):本机文件条目行 ───────────────────────────────────────────────────────────────────────
const { packageStoreFixture } = await import("./package-store-fixture")
const { readNativeSources } = await import("../src/main/packages-store/native-sources")
let nativeLedger: ReturnType<typeof packageStoreFixture> | undefined
const { createNativeSources } = await import("../src/main/native-sources")
const { ToastViewport } = await import("../src/renderer/codepuppy-ui/Toast")
const nativeHome = "/home/native-user"
async function nativeFixture(input: { consent?: "granted" | "awaiting-consent" | "consent-denied"; descriptions?: Record<string, unknown>[] } = {}) {
  const fs = await import("node:fs")
  const os = await import("node:os")
  const path = await import("node:path")
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "hub-native-"))
  await nativeLedger?.close()
  nativeLedger = packageStoreFixture(root)
  const reloads: string[] = []
  nativeMain = createNativeSources({
    root: () => root,
    home: nativeHome,
    descriptions: async () => ({ skills: input.descriptions ?? [], agents: [], commands: [] }),
    consent: () => input.consent ?? "granted",
    pending: () => false,
    defaultDirectory: () => "/work/any",
    ownRoots: () => [path.join(root, "user-data")],
    requestReload: (reason) => void reloads.push(reason),
    log: () => {},
  })
  return { root, reloads, ledger: () => readNativeSources() }
}
function mountToasts() {
  const root = document.createElement("div")
  root.className = "a-ui"
  document.body.append(root)
  disposals.push(render(() => createComponent(ToastViewport, {}), root))
}

test("native file rows show directory, menu switch, removal group and rejoin", async () => {
  reset()
  const skill = `${nativeHome}/.claude/skills/review-pr/SKILL.md`
  const command = `${nativeHome}/.config/opencode/commands/release-notes.md`
  const native = await nativeFixture({ descriptions: [{ id: "review-pr", path: skill, description: "审查拉取请求，按严重程度列出问题和修改建议" }] })
  await nativeMain!.sync("/work/any", [{ file: skill, kind: "skill", entry: "review-pr", active: true }, { file: command, kind: "command", entry: "release-notes", active: true }])
  mountToasts()
  mount("skills")
  const row = () => q('[data-group="installed"] [data-native-entry="review-pr"]')
  await waitFor(() => expect(row()).toBeInstanceOf(HTMLElement))
  expect(q("[data-native-name]", row()!)?.textContent).toBe("review-pr")
  expect(q("[data-native-directory]", row()!)?.getAttribute("data-native-directory")).toBe("~/.claude/skills")
  // 0.3.7 r2:卡上写来源「本机全局 / 当前项目」,不写安装目录(目录留在悬停提示与详情页里)。
  expect(q("[data-native-directory]", row()!)?.textContent).toBe("本机全局")
  expect(row()!.textContent).not.toContain("~/.claude")
  expect(q("[data-native-directory] i", row()!)).toBeNull()
  expect(row()!.textContent).toContain("审查拉取请求")
  const commandRow = q('[data-group="installed"] [data-native-entry="release-notes"]')!
  expect(q("[data-native-name]", commandRow)?.textContent).toBe("/release-notes")
  expect(q("[data-native-directory]", commandRow)?.getAttribute("data-native-directory")).toBe("~/.config/opencode")
  // 「…」菜单与包同一组:开启开关 / 管理 / 移除
  click(q("[data-more]", row()!))
  await waitFor(() => expect(q('[role="switch"]')).toBeInstanceOf(HTMLElement))
  expect(q('[role="switch"]')?.getAttribute("aria-checked")).toBe("true")
  click(q('[role="switch"]'))
  await waitFor(() => expect(row()?.textContent).toContain("已关闭"))
  expect(native.ledger().find((item) => item.entry === "review-pr")).toMatchObject({ desiredState: "disabled", removed: false })
  // 移除:行离开「已安装」,进收起的「已移除 1」,提示说明文件还在
  click(q("[data-more]", row()!))
  await waitFor(() => expect(qa("button").some((button) => button.textContent?.trim() === "移除")).toBe(true))
  click(qa("button").find((button) => button.textContent?.trim() === "移除")!)
  await waitFor(() => expect(row()).toBeNull())
  await waitFor(() => expect(document.body.textContent).toContain("已移除『review-pr』"))
  expect(document.body.textContent).toContain("文件仍在原处，可在「已移除」里重新加入。")
  const removedGroup = () => q('[data-group-id="native-removed"]')
  expect(removedGroup()?.textContent).toContain("已移除")
  expect(removedGroup()?.textContent).toContain("1")
  expect(q('[data-native-rejoin]')).toBeNull()
  click(q(".codepuppy-ext-grp-toggle", removedGroup()!))
  await waitFor(() => expect(q('[data-native-rejoin]')).toBeInstanceOf(HTMLElement))
  expect(q('[data-native-rejoin]')?.getAttribute("aria-label")).toBe("重新加入 review-pr")
  expect(q('[data-group="native-removed"] [data-more]')).toBeNull()
  click(q('[data-native-rejoin]'))
  await waitFor(() => expect(row()).toBeInstanceOf(HTMLElement))
  await waitFor(() => expect(document.body.textContent).toContain("已重新加入『review-pr』"))
  expect(row()?.textContent).not.toContain("已关闭")
  expect(removedGroup()).toBeNull()
  expect(native.ledger().find((item) => item.entry === "review-pr")).toMatchObject({ desiredState: "enabled", removed: false })
  expect(native.reloads).toHaveLength(3)
})

test("native project rows show consent words and the manage page writes the full path", async () => {
  for (const consent of ["awaiting-consent", "consent-denied"] as const) {
    reset()
    const project = "/tmp/hub-native-project"
    const plugin = `${project}/.opencode/plugins/notify-on-finish.js`
    const mcp = `${nativeHome}/.config/opencode/opencode.json`
    await nativeFixture({ consent })
    await nativeMain!.sync(project, [
      { file: plugin, kind: "plugin", entry: "notify-on-finish.js", target: plugin, active: true },
      { file: `${project}/.codepuppy/opencode.json`, kind: "mcp", entry: "staging-db", active: true },
      { file: mcp, kind: "mcp", entry: "postgres-local", active: true },
    ])
    pathname = hrefFor.directory(project)
    mount("connectors")
    const projectRow = () => q('[data-group="project"] [data-native-entry="notify-on-finish.js"]')
    await waitFor(() => expect(projectRow()).toBeInstanceOf(HTMLElement))
    expect(q("[data-native-name]", projectRow()!)?.textContent).toBe("notify-on-finish")
    expect(q("[data-native-directory]", projectRow()!)?.getAttribute("data-native-directory")).toBe(".opencode")
    expect(q("[data-native-directory]", projectRow()!)?.textContent).toBe("当前项目")
    expect(projectRow()!.textContent).toContain(consent === "consent-denied" ? "项目同意已拒绝" : "等待项目同意")
    expect(projectRow()!.textContent).toContain("插件")
    const db = q('[data-group="project"] [data-native-entry="staging-db"]')!
    expect(q("[data-native-directory]", db)?.getAttribute("data-native-directory")).toBe(".codepuppy")
    expect(db.textContent).toContain("连接器")
    const global = q('[data-group="installed"] [data-native-entry="postgres-local"]')!
    expect(q("[data-native-directory]", global)?.getAttribute("data-native-directory")).toBe("~/.config/opencode")
    expect(global.textContent).not.toContain("等待项目同意")
    if (consent === "awaiting-consent") {
      // 0.3.7 r2:等待同意的项目条目,卡上就是「允许」(与打开项目时同一个项目同意确认,不是另一套)。
      expect(q("[data-more]", projectRow()!)).toBeNull()
      expect(q("[data-native-allow]", projectRow()!)?.textContent).toBe("允许")
      click(q("[data-native-allow]", projectRow()!))
      await waitFor(() => expect(calls.trustCheck).toEqual([`${project}#hub-allow`]))
      await waitFor(() => expect(calls.reloadRequest).toEqual([expect.objectContaining({ reason: "project trusted" })]))
    } else {
      // 已拒绝的项目:开关照常可拨,状态仍是项目同意那一词
      click(q("[data-more]", projectRow()!))
      await waitFor(() => expect(q('[role="switch"]')).toBeInstanceOf(HTMLElement))
      click(q('[role="switch"]'))
      await waitFor(() => expect(projectRow()?.textContent).toContain("项目同意已拒绝"))
    }
    // 管理页:来源 = 本机文件 + 完整路径;生效范围按目录
    click(projectRow())
    await waitFor(() => expect(q("[data-native-detail]")).toBeInstanceOf(HTMLElement))
    expect(q("[data-native-source-path]")?.textContent).toBe(`本机文件${plugin}`)
    expect(q("[data-native-detail]")?.textContent).toContain("仅当前项目")
    expect(q("[data-native-detail]")?.textContent).toContain("1 个插件")
    expect(q("[data-native-detail]")?.textContent).not.toContain("版本")
    expect(q("[data-native-detail] [data-more]")).toBeInstanceOf(HTMLElement)
    click(q(".codepuppy-ext-crumb-link"))
    await waitFor(() => expect(q("[data-native-detail]")).toBeNull())
    click(q('[data-group="installed"] [data-native-entry="postgres-local"]'))
    await waitFor(() => expect(q("[data-native-detail]")?.textContent).toContain("我的所有项目"))
  }
})

afterAll(async () => { await nativeLedger?.close() })


test("runtime folder install reaches one risk modal and an installed code row only after allowance", async () => {
  reset()
  const { createPluginSources } = await import("../src/main/plugin-sources")
  const { captureFixture } = await import("../test-fixtures/plugin-helper/fixture")
  const { HOST_CODE_DISCLOSURE } = await import("../../ext/host/shared/host-code")
  const sources = createPluginSources({ catalog: async () => [] })
  const prepared = await sources.prepareCapture(await captureFixture("superpowers", {}, "opencode"))
  const previous = { preparePluginSource: window.api.ext.preparePluginSource, installFromSource: window.api.ext.installFromSource, hostCode: window.api.ext.hostCode }
  const confirmations: unknown[] = []
  const rows: import("../../ext/host/shared/host-code").HostCodeRuntimeView[] = []
  Object.assign(window.api.ext, {
    preparePluginSource: async () => ({ ok: true, prepared }),
    installFromSource: async () => ({ ok: false, code: "consent-required", detail: "host-code" }),
    hostCode: {
      view: async () => ({ ok: true, value: [...rows] }),
      preview: async () => ({ ok: true, value: { previewId: "hub-runtime-preview", name: "superpowers", sourceLabel: "https://github.com/obra/superpowers", revisionLabel: "recorded-commit", consentRequired: true, disclosure: "host-code-unsandboxed-v1" } }),
      confirm: async (input: unknown) => { confirmations.push(input); rows.push({ packageId: "opencode:superpowers", scopeKey: "", name: "superpowers", sourceLabel: "https://github.com/obra/superpowers", revisionLabel: "recorded-commit", state: "normal" }); return { ok: true, value: { packageId: "opencode:superpowers", enabled: true } } },
    },
  })
  try {
    mount()
    await openMenu(q("[data-more='add']")); click(q("[data-menu-item='folder']"))
    await waitFor(() => expect(q("[data-runtime-install-risk]")).not.toBeNull())
    expect(q("[role=dialog]")?.textContent).toContain(HOST_CODE_DISCLOSURE)
    expect(confirmations).toEqual([])
    click(qa("[role=dialog] button").find(node => node.textContent === "允许并安装") ?? null)
    await waitFor(() => expect(q('[data-runtime-plugin="opencode:superpowers"]')).not.toBeNull())
    expect(confirmations).toHaveLength(1)
    expect(q('[data-runtime-plugin]')?.textContent).toContain("运行代码 · 无沙盒")
    expect(q('[role=dialog]')).toBeNull()
  } finally { reset(); Object.assign(window.api.ext, previous) }
})

// Integration: actual Hub/useExtensions/Banner; only main IPC and engine responses are substituted.
for (const source of ["hub", "inventory"] as const) test(`degraded ${source} records remain visible above the Hub pages`, async () => {
  reset()
  if (source === "hub") hubWarnings = ["扩展记录无法读取"]
  if (source === "inventory") inventoryError = { code: "integrity", message: "扩展记录无法读取" }
  mount()
  await waitFor(() => expect(q(".a-banner.warning")?.textContent).toContain("当前列表可能不完整"))
  expect(qa(".codepuppy-ext-tab")).toHaveLength(4)
  if (source === "hub") {
    hubWarnings = []
    for (const listener of hubListeners) listener()
    await waitFor(() => expect(q(".a-banner.warning")).toBeNull())
  }
})

test("healthy extension records do not show a degraded-store warning", async () => {
  reset()
  mount()
  await waitFor(() => expect(qa(".codepuppy-ext-tab")).toHaveLength(4))
  await flush()
  expect(q(".a-banner.warning")).toBeNull()
})

// #1994 §2.2-D:行只读 main 的投影;只有本包自己的操作在跑才转圈。别的包在装、连接器在连,都不让它转。
test("#1994 a bystander package never spins; connecting is static and authorized-but-disconnected is named", async () => {
  reset()
  const entry = await realInstalledPackage(0)
  mcpStates.github = { status: "pending" }
  const projection = (state: string, operation: string = "idle") => ({
    packageId: entry.id, scopeKey: "", installed: true, enabled: true, revision: 1,
    operation: operation === "idle" ? { kind: "idle" } : { kind: operation, operationId: "op_1", startedAt: 0 },
    components: [], observation: "current", display: { state, actions: [] },
  })
  projections = [projection("enabled")]
  mount()
  await waitFor(() => expect(q(`[data-installed-package="${entry.id}"]`)).toBeInstanceOf(HTMLElement))
  // 连接器在引擎里 pending(别人的重载 / 探测)不是这个包的操作 ⇒ 不出现「正在生效」。
  await new Promise((resolve) => setTimeout(resolve, 50))
  expect(q(`[data-installed-package="${entry.id}"]`)?.textContent).not.toContain("正在生效")
  expect(q(`[data-installed-package="${entry.id}"] [data-tone="progress"]`)).toBeNull()
  projections = [projection("connecting")]
  for (const listener of hubListeners) listener()
  await waitFor(() => expect(q(`[data-installed-package="${entry.id}"]`)?.textContent).toContain("正在连接工具"))
  expect(q(`[data-installed-package="${entry.id}"] [data-tone="progress"]`)).toBeNull()
  projections = [projection("authorized_disconnected")]
  for (const listener of hubListeners) listener()
  await waitFor(() => expect(q(`[data-installed-package="${entry.id}"]`)?.textContent).toContain("工具未连接"))
  projections = [projection("enabled", "installing")]
  for (const listener of hubListeners) listener()
  await waitFor(() => expect(q(`[data-installed-package="${entry.id}"]`)?.textContent).toContain("正在安装"))
})


// ── #2000:一个包在一个文件夹里只有一个状态 —— 原生单条连接器(如 Git)的行也只读投影 ─────────────────────────────
const mcpComponent = (name: string, readiness: Record<string, unknown>) => ({ componentId: `mcp:${name}`, kind: "mcp", name, ...readiness })

test("#2000 Git connector in a folder that is not a Git repository: the row says so, no red 未能启用 and no 重连", async () => {
  reset()
  receipts = [receipt("mcp:git", "git", "mcp")]
  // 引擎真实形状:带登记码的失败原文(`[codepuppy:workspace_not_git]`)。
  mcpStates.git = { status: "failed", error: "[codepuppy:workspace_not_git] workspace is not a git repository" }
  const readiness = { auth: { kind: "not_required" }, connection: { kind: "inapplicable", reason: "not_git_repo" }, loaded: "loaded" }
  projections = [{ ...statusOf("mcp:git", "inapplicable", { actions: ["details"], components: [mcpComponent("git", readiness)] }), readiness, displayName: "Git", surface: "native" }]
  mount()
  const row = () => q("[data-installed-row='mcp:git']")
  await waitFor(() => expect(q("[data-status-word]", row()!)?.textContent).toBe("这个文件夹不是 Git 仓库"))
  expect(row()?.textContent).not.toContain("未能启用")
  expect(q("[data-tone='err']", row()!)).toBeNull()
  expect(q("[data-managed-action]", row()!)).toBeNull()
  expect(row()?.textContent).not.toContain("重连")
})

// AC-10 / AC-12:main 这一轮读不到引擎、连接器还没有一次有效观测(冷启动:observation=unavailable,loaded=unknown,display 写正在连接)
// ⇒ 行上写「检查中」,与详情同一个词;点过的「重连」不据这份投影一直转圈,落定后照常说没连上。
test("AC-12 a cold unobserved row reads 检查中, and a clicked 重连 is released when main can only give an unavailable projection", async () => {
  reset()
  receipts = [receipt("mcp:files", "files", "mcp")]
  mcpStates.files = { status: "failed", error: "[codepuppy:transport_closed] closed" }
  // 每次给一份新对象:store 的 reconcile 会就地改写它拿到过的那一份。
  const disconnected = () => ({ auth: { kind: "authenticated" }, connection: { kind: "disconnected", canReconnect: true }, loaded: "loaded" })
  const unread = () => ({ auth: { kind: "not_required" }, connection: { kind: "connecting" }, loaded: "unknown" })
  const native = (state: string, readiness: Record<string, unknown>, observation = "current") => ({ ...statusOf("mcp:files", state, { actions: state === "authorized_disconnected" ? ["reconnect", "reauthorize"] : ["details"], components: [mcpComponent("files", readiness)] }), readiness, observation, displayName: "Files", surface: "native" })
  projections = [native("connecting", unread(), "unavailable")]
  mount()
  const row = () => q("[data-installed-row='mcp:files']")!
  await waitFor(() => expect(q("[data-status-word]", row())?.textContent).toBe("检查中"))
  expect(row().textContent).not.toContain("正在连接工具")

  projections = [native("authorized_disconnected", disconnected())]
  refreshHub()
  const button = () => q<HTMLButtonElement>("[data-managed-action]", row())
  await waitFor(() => expect(button()?.textContent).toBe("重连"))
  let settle!: () => void
  reconnectPending = new Promise((resolve) => (settle = resolve))
  reconnectOk = false
  click(button())
  await waitFor(() => expect(reconnects).toHaveLength(1))
  // 重连途中引擎换代:main 只给得出冷读的投影。请求落定(没连上)后按钮放下、不一直转圈,行上写「检查中」。
  projections = [native("connecting", unread(), "unavailable")]
  refreshHub()
  settle()
  await waitFor(() => expect(button()?.getAttribute("aria-busy") ?? null).toBeNull())
  expect(q("[data-status-word]", row())?.textContent).toBe("检查中")
  expect(q("[data-status-word]", row())?.getAttribute("data-status-word")).toBe("checking_connection")
})

test("#2000 a connector that needs sign-in shows its display name, one 需要登录 word and one 登录 action", async () => {
  reset()
  receipts = [receipt("mcp:blender-bridg-a91fcb0990", "blender-bridg-a91fcb0990", "mcp")]
  mcpStates["blender-bridg-a91fcb0990"] = { status: "needs_auth" }
  const readiness = { auth: { kind: "needs_auth" }, connection: { kind: "not_applicable" }, loaded: "loaded" }
  projections = [{ ...statusOf("mcp:blender-bridg-a91fcb0990", "needs_auth", { actions: ["authorize"], components: [mcpComponent("blender-bridg-a91fcb0990", readiness)] }), readiness, displayName: "Blender Bridge", surface: "native" }]
  mount()
  const row = () => q("[data-installed-row='mcp:blender-bridg-a91fcb0990']")
  await waitFor(() => expect(q("[data-status-word]", row()!)?.textContent).toBe("需要登录"))
  expect(q("b", row()!)?.textContent).toBe("Blender Bridge")
  expect(row()?.textContent).not.toContain("blender-bridg-a91fcb0990")
  expect(qa("[data-managed-action]", row()!).map((node) => node.textContent)).toEqual(["登录"])
  expect(q("[data-mcp-authorize]", row()!)).toBeNull()
  // #2000 UX-03:行上的「登录」打开同一个登录对话框(样张 #hub-stage-oauth),不在背后直接开浏览器。
  click(q("[data-managed-action='authorize']", row()!))
  await waitFor(() => expect(q('[data-stage-oauth="mcp:blender-bridg-a91fcb0990"]')?.getAttribute("data-stage-phase")).toBe("intro"))
  expect(q(".ui-dialog")?.textContent).toContain("连接 Blender Bridge 账户")
  expect(calls.auth).toEqual([])
})

test("#2000 a clicked 重连 stays in place, busy, while the tools connect; then the row shows the result", async () => {
  reset()
  receipts = [receipt("mcp:files", "files", "mcp")]
  mcpStates.files = { status: "failed", error: "[codepuppy:transport_closed] closed" }
  const disconnected = { auth: { kind: "authenticated" }, connection: { kind: "disconnected", canReconnect: true }, loaded: "loaded" }
  const native = (state: string, readiness: Record<string, unknown>, operation?: string) => ({ ...statusOf("mcp:files", state, { operation, actions: state === "authorized_disconnected" ? ["reconnect", "reauthorize"] : ["details"], components: [mcpComponent("files", readiness)] }), readiness, displayName: "Files", surface: "native" })
  projections = [native("authorized_disconnected", disconnected)]
  let settle!: () => void
  reconnectPending = new Promise((resolve) => (settle = resolve))
  mount()
  const row = () => q("[data-installed-row='mcp:files']")!
  const button = () => q<HTMLButtonElement>("[data-managed-action]", row())
  await waitFor(() => expect(button()?.textContent).toBe("重连"))
  click(button())
  await waitFor(() => expect(reconnects).toHaveLength(1))
  // main 把它投影成「正在连接」:投影里已没有「重连」,被点的按钮仍在原处转圈。
  projections = [native("connecting", { ...disconnected, connection: { kind: "connecting" } }, "reconnecting")]
  refreshHub()
  await waitFor(() => expect(q("[data-status-word]", row())?.textContent).toBe("正在连接工具"))
  expect(button()?.textContent).toBe("重连")
  expect(button()?.getAttribute("aria-busy")).toBe("true")
  settle()
  await new Promise((resolve) => setTimeout(resolve, 20))
  expect(button()?.getAttribute("aria-busy")).toBe("true")
  // 落定:已启用 ⇒ 只剩名称与说明,按钮放下。
  projections = [native("enabled", { ...disconnected, connection: { kind: "connected", toolCount: 3 } })]
  refreshHub()
  await waitFor(() => expect(button()).toBeNull())
  expect(q("[data-status-word]", row())).toBeNull()
})

test("#2000 the detail's 重连 stays in its row, busy, while the tools connect, then the row shows the result", async () => {
  reset()
  const entry = await realInstalledPackage(0)
  const componentId = entry.entries[0]!.id
  const at = (state: string, connection: Record<string, unknown>, operation?: string) => {
    const readiness = { auth: { kind: "authenticated" }, connection, loaded: "loaded" }
    return { ...statusOf(entry.id, state, { operation, actions: state === "authorized_disconnected" ? ["reconnect", "reauthorize"] : state === "enabled" ? ["reconnect", "reauthorize", "details"] : ["details"], components: [mcpComponent("github", readiness)] }), readiness, displayName: "GitHub" }
  }
  void componentId
  projections = [at("authorized_disconnected", { kind: "disconnected", canReconnect: true })]
  let settle!: () => void
  reconnectPending = new Promise((resolve) => (settle = resolve))
  mount()
  await managePackage(entry.id)
  const reconnect = () => q<HTMLButtonElement>("[data-connector] [data-detail-test-connection]")
  await waitFor(() => expect(reconnect()?.textContent).toBe("重连"))
  click(reconnect())
  await waitFor(() => expect(reconnects).toHaveLength(1))
  projections = [at("connecting", { kind: "connecting" }, "reconnecting")]
  refreshHub()
  await waitFor(() => expect(q("[data-connector]")?.textContent).toContain("正在连接"))
  expect(reconnect()?.getAttribute("aria-busy")).toBe("true")
  settle()
  await new Promise((resolve) => setTimeout(resolve, 20))
  expect(reconnect()?.getAttribute("aria-busy")).toBe("true")
  projections = [at("enabled", { kind: "connected", toolCount: 4 })]
  refreshHub()
  await waitFor(() => expect(q("[data-connector]")?.textContent).toContain("4 个工具"))
  expect(q('[data-stage-action][aria-busy="true"]')).toBeNull()
})

// #2000(样张 #hub-stage-status):管理页没有定制中心的页头;页头 = 名称 + 状态词、主机与来源、「测试连接」与「⋯」;
// 下面「工具 / 设置」两页,「工具」只列这个包自己的服务。点过的「测试连接」在连接落定之前一直转圈。
test("#2000 the management page header carries the word, host, source and a 测试连接 that stays busy; 工具 lists only this package's tools", async () => {
  reset()
  const entry = await realInstalledPackage(0)
  installedPackages[0] = { ...installedPackages[0]!, remoteHosts: ["api.githubcopilot.com"] }
  const at = (state: string, connection: Record<string, unknown>, operation?: string) => {
    const readiness = { auth: { kind: "authenticated" }, connection, loaded: "loaded" }
    return { ...statusOf(entry.id, state, { operation, actions: state === "enabled" ? ["reconnect", "reauthorize", "details"] : ["details"], components: [mcpComponent("github", readiness)] }), readiness, displayName: "GitHub" }
  }
  projections = [at("enabled", { kind: "connected", toolCount: 2 })]
  pathname = hrefFor.directory("/tmp/hub-project-control")
  const service = (origin: string, names: string[]) => ({
    source: "mcp", origin, class: "third-party-mcp", authority: { kind: "not-asserted" }, bindingDigest: "sha256:" + "a".repeat(64),
    tools: names.map((name) => ({ identity: { source: "mcp", origin, name }, technicalId: name, canonical: `mcp:${origin}:${name}`, authority: { kind: "not-asserted" }, bindingDigest: "sha256:" + "a".repeat(64), effective: { state: "ask", action: "ask", reason: { kind: "default", class: "third-party-mcp" } }, newlyDiscovered: false })),
  })
  const inventory = { version: 1, partition: { account: "anonymous", workspace: "prj_1" }, user: { status: "ok" }, managed: { status: "ok" }, classRecords: [], services: [service("github", ["list_repos", "create_issue"]), service("context7", ["get-library-docs"])], invalid: { count: 0, entries: [] } }
  const api = window.api as unknown as { toolPolicy: unknown }
  const previous = api.toolPolicy
  api.toolPolicy = { inventory: async () => ({ ok: true as const, inventory: structuredClone(inventory), capabilities: [] }), setRecord: async () => ({ ok: true }), removeRecord: async () => ({ ok: true }), reset: async () => ({ ok: true }) }
  let settle!: () => void
  reconnectPending = new Promise((resolve) => (settle = resolve))
  const engineCallsBefore = engine.calls.length
  try {
    mount()
    openPackageManagement(entry.id)
    await waitFor(() => expect(q("[data-package-detail]")?.getAttribute("data-package-detail")).toBe(entry.id))
    expect(q(".codepuppy-ext-pagehd")).toBeNull()
    expect(q("[data-detail-search], .codepuppy-ext-search")).toBeNull()
    await waitFor(() => expect(q("[data-detail-status]")?.textContent).toBe("已就绪"))
    expect(q(".ui-entity .meta")?.textContent).toContain("我的所有项目")
    expect(q(".ui-entity .meta")?.textContent).toContain("定制中心")
    expect(qa('[data-package-detail] [role="tab"]').map(node => node.textContent)).toEqual(["连接器1", "工具2", "调用记录"])
    expect(q("[data-detail-figures]")).toBeNull()
    expect(engine.calls.slice(engineCallsBefore).some(item => item.path === "/api/session")).toBe(false)
    const test = () => q<HTMLButtonElement>('[data-connector] [data-detail-test-connection]')
    click(test())
    await waitFor(() => expect(reconnects).toHaveLength(1))
    expect(test()?.getAttribute("aria-busy")).toBe("true")
    projections = [at("connecting", { kind: "connecting" }, "reconnecting")]
    refreshHub()
    await waitFor(() => expect(q("[data-detail-status]")?.textContent).toBe("部分就绪 0 / 1 个连接器可用"))
    settle()
    await flush()
    expect(test()?.getAttribute("aria-busy")).toBe("true")
    projections = [at("enabled", { kind: "connected", toolCount: 2 })]
    refreshHub()
    await waitFor(() => expect(q("[data-detail-status]")?.textContent).toBe("已就绪"))
    await waitFor(() => expect(test()?.getAttribute("aria-busy")).not.toBe("true"))
    await openDetailTab("工具")
    await waitFor(() => expect(q('[data-tools-row="mcp:github:list_repos"]')).toBeInstanceOf(HTMLElement))
    expect(q('[data-tools-row="mcp:github:create_issue"]')).toBeInstanceOf(HTMLElement)
    expect(q('[data-tools-row="mcp:context7:get-library-docs"]')).toBeNull()
    expect(qa('[data-detail-tab="tools"] th').map(node => node.textContent)).toEqual(["工具", "风险", "权限"])

  } finally {
    api.toolPolicy = previous
  }
})

// #2000(样张 #hub-stage-enabled):「工具」页是一张表 —— 工具 / 风险 / 权限,上面搜索工具与「全部工具」,下面「n / m 项」;
// 风险只看服务端给工具的只读 / 破坏性提示,没给就不标。「调用记录」页列这个连接器在各对话里的调用,最新的在上:时间 · 工具 · 结果 · 用时。
// 页签上面是工具数、本周调用(旁边七天走势)/ 平均用时 / 最近使用,工具表有「本周调用」一列 —— 调用的数都从同一份调用记录算,
// 本周 = 今天和之前六天;工具名用服务端给的 title。
test("#2000 the connector's 工具 page is a table with 风险 from the server's hints and a 权限 per tool; 调用记录 lists its calls newest first", async () => {
  reset()
  const entry = await realInstalledPackage(0)
  const readiness = { auth: { kind: "authenticated" }, connection: { kind: "connected", toolCount: 4 }, loaded: "loaded" }
  projections = [{ ...statusOf(entry.id, "enabled", { actions: ["reconnect", "details"], components: [mcpComponent("github", readiness)] }), readiness, displayName: "GitHub" }]
  pathname = hrefFor.directory("/tmp/hub-project-control")
  const digest = "sha256:" + "a".repeat(64)
  const tool = (origin: string, name: string, annotations?: Record<string, boolean>, title?: string) => ({ identity: { source: "mcp", origin, name }, technicalId: `${origin}_${name}`, canonical: `mcp:${origin}:${name}`, authority: { kind: "not-asserted" }, bindingDigest: digest, effective: { state: "ask", action: "ask", reason: { kind: "default", class: "third-party-mcp" } }, newlyDiscovered: false, ...(annotations ? { annotations } : {}), ...(title ? { title } : {}) })
  const service = (origin: string, tools: unknown[]) => ({ source: "mcp", origin, class: "third-party-mcp", authority: { kind: "not-asserted" }, bindingDigest: digest, tools })
  const inventory = { version: 1, partition: { account: "anonymous", workspace: "prj_1" }, user: { status: "ok" }, managed: { status: "ok" }, classRecords: [], invalid: { count: 0, entries: [] }, services: [
    service("github", [tool("github", "create_issue", { readOnlyHint: false, destructiveHint: false }), tool("github", "delete_repo", { destructiveHint: true }), tool("github", "get_me"), tool("github", "list_repos", { readOnlyHint: true }, "列出仓库")]),
    service("context7", [tool("context7", "get-library-docs", { readOnlyHint: true })]),
  ] }
  const writes: unknown[] = []
  const writeScopes: unknown[] = []
  const api = window.api as unknown as { toolPolicy: unknown }
  const previous = api.toolPolicy
  api.toolPolicy = { inventory: async () => ({ ok: true as const, inventory: structuredClone(inventory), capabilities: [] }), setRecord: async (input: { record: unknown; scope?: unknown }) => { writeScopes.push(input.scope); writes.push(input.record); return { ok: true } }, removeRecord: async () => ({ ok: true }), reset: async () => ({ ok: true }) }
  // 引擎里存着的调用:两段对话,夹着别的连接器与内置工具的调用(不该出现)。新的那段在昨天和三天前的中午,旧的那段在八天前
  // (不在本周)。时刻都按本地日期定,七天走势每格是几次就是确定的。
  const now = Date.now()
  const today = new Date(now)
  const day = (daysAgo: number, hour: number, minute = 0, second = 0) => new Date(today.getFullYear(), today.getMonth(), today.getDate() - daysAgo, hour, minute, second).getTime()
  const old = day(8, 12)
  const display = (origin: string, name: string) => ({ codepuppyDisplay: { identity: { source: "mcp", origin, name }, technicalId: `${origin}_${name}`, authority: { kind: "not-asserted" } } })
  const call = (id: string, origin: string, name: string, status: "completed" | "error" | "running", at: number, ms?: number) => ({
    type: "tool", id, name: `${origin}_${name}`,
    state: status === "completed" ? { status, input: {}, content: [{ type: "text", text: "ok" }], metadata: display(origin, name) } : status === "error" ? { status, input: {}, error: { type: "unknown", message: "boom" }, metadata: display(origin, name) } : { status, input: {}, metadata: display(origin, name) },
    time: { created: at - 50, ran: at, ...(ms === undefined ? {} : { completed: at + ms }) },
  })
  const assistant = (id: string, at: number, content: unknown[]) => ({ id, type: "assistant", time: { created: at }, agent: "build", model: { id: "m", providerID: "p" }, content })
  engine.state.sessions = [
    { id: "ses_old", time: { created: old - 86_400_000, updated: old + 3_600_000 }, location: { directory: "/tmp/hub-project-control" } },
    { id: "ses_new", time: { created: day(3, 11), updated: day(1, 12, 1) }, location: { directory: "/tmp/hub-project-control" } },
  ]
  engine.state.messages = {
    ses_old: [assistant("msg_o1", old, [call("c_o1", "github", "list_repos", "completed", old, 65_000), call("c_o2", "context7", "get-library-docs", "completed", old + 5_000, 300)])],
    ses_new: [
      assistant("msg_n1", day(3, 12), [call("c_n1", "github", "list_repos", "completed", day(3, 12), 900), { type: "tool", id: "c_n2", name: "read", state: { status: "completed", input: {}, content: [{ type: "text", text: "x" }] }, time: { created: day(3, 12, 1), completed: day(3, 12, 2) } }]),
      assistant("msg_n2", day(1, 12), [call("c_n3", "github", "create_issue", "error", day(1, 12), 2_500), call("c_n4", "github", "get_me", "running", day(1, 12, 0, 30))]),
    ],
  }
  try {
    mount()
    openPackageManagement(entry.id)
    await waitFor(() => expect(q("[data-package-detail]")?.getAttribute("data-package-detail")).toBe(entry.id))
    expect(qa('[data-package-detail] [role="tab"]').map((node) => node.textContent)).toEqual(["连接器1", "工具4", "调用记录"])
    await openDetailTab("工具")
    // 工具:一张表,只列这个连接器自己的工具;风险按提示,没提示的不标。
    await waitFor(() => expect(qa('[data-detail-tab="tools"] table.ui-table [data-tools-row]').map((node) => node.textContent)).toEqual(["create_issue", "delete_repo", "get_me", "列出仓库"]))
    expect(qa("[data-detail-figures] dt").map((node) => node.textContent)).toEqual([])
    const showTab = (label: string) => {
      const node = qa('[data-package-detail] [role="tab"]').find(item => item.textContent?.startsWith(label))!
      for (const type of ["pointerdown", "mousedown", "pointerup", "mouseup", "click"]) node.dispatchEvent(new MouseEvent(type, { bubbles: true, button: 0 }))
    }
    expect(q("[data-detail-figures]")).toBeNull()
    expect(qa('[data-detail-tab="tools"] th').map(node => node.textContent)).toEqual(["工具", "风险", "权限"])
    const row = (name: string) => q(`[data-tools-row="mcp:github:${name}"]`)!.closest("tr")!
    expect(["create_issue", "delete_repo", "get_me", "list_repos"].map((name) => row(name).querySelector(".ui-risk")?.textContent ?? "")).toEqual(["修改", "高危", "修改", "修改"])
    expect(row("delete_repo").querySelector(".ui-select")?.textContent).toContain("跟随默认")
    expect(q('[data-detail-tab="tools"] .ui-table-bar')?.textContent).not.toContain("全部工具")
    expect(q('[data-detail-tab="tools"] .ui-table-foot')?.textContent).toBe("4 / 4 项")
    // 权限:改一行就写这一个工具的设置。
    row("delete_repo").querySelector(".ui-select")!.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, cancelable: true, button: 0, pointerType: "mouse" }))
    await waitFor(() => expect(qa("[role='option']").map((node) => node.textContent)).toEqual(["跟随默认", "始终启用", "每次询问", "停用"]))
    click(qa("[role='option']").find((node) => node.textContent === "停用") ?? null)
    await waitFor(() => expect(writes).toEqual([{ selector: { level: "tool", canonical: "mcp:github:delete_repo" }, state: "disabled" }]))
    expect(writeScopes).toEqual([{ kind: "user" }])
    // 搜索工具。
    const search = q<HTMLInputElement>('[data-detail-tab="tools"] .ui-table-bar input[type="search"]')!
    search.value = "repo"
    search.dispatchEvent(new Event("input", { bubbles: true }))
    await waitFor(() => expect(qa('[data-detail-tab="tools"] [data-tools-row]').map((node) => node.textContent)).toEqual(["delete_repo", "列出仓库"]))
    expect(q('[data-detail-tab="tools"] .ui-table-foot')?.textContent).toBe("2 / 4 项")
    // 调用记录:只有 GitHub 的调用,最新的在上。
    const tab = qa('[data-package-detail] [role="tab"]').find((node) => node.textContent === "调用记录")!
    for (const type of ["pointerdown", "mousedown", "pointerup", "mouseup", "click"]) tab.dispatchEvent(new MouseEvent(type, { bubbles: true, button: 0 }))
    await waitFor(() => expect(qa('[data-detail-tab="calls"] [data-call-tool]').map((node) => node.textContent)).toEqual(["get_me", "create_issue", "列出仓库", "列出仓库"]))
    expect(qa('[data-detail-tab="calls"] [data-call-result]').map((node) => node.textContent)).toEqual(["进行中", "失败", "成功", "成功"])
    expect(qa('[data-detail-tab="calls"] [data-call-duration]').map((node) => node.textContent)).toEqual(["", "2.5 秒", "0.9 秒", "1 分 5 秒"])
    const times = qa('[data-detail-tab="calls"] [data-call-time]').map((node) => node.textContent ?? "")
    expect(times[0]).toMatch(/^(今天|昨天) \d\d:\d\d$/)
    expect(times[3]).toMatch(/^(昨天|\d\d-\d\d) \d\d:\d\d$/)
  } finally {
    api.toolPolicy = previous
    engine.state.sessions = []
    engine.state.messages = {}
  }
})

// 审计 R2 #2/#3:「调用记录」只读详情所在项目里的对话 —— 别的项目装了同名连接器、指向别的服务,它的调用不算这个;
// 离开这一页,正在读的那一次就停,不再往下读别的对话。
test("#2000 R2 调用记录 reads only this project's conversations, and leaving the tab stops the read", async () => {
  reset()
  const entry = await realInstalledPackage(0)
  const readiness = { auth: { kind: "authenticated" }, connection: { kind: "connected", toolCount: 1 }, loaded: "loaded" }
  projections = [{ ...statusOf(entry.id, "enabled", { actions: ["reconnect", "details"], components: [mcpComponent("github", readiness)] }), readiness, displayName: "GitHub" }]
  pathname = hrefFor.directory("/tmp/hub-project-control")
  const api = window.api as unknown as { toolPolicy: unknown }
  const previous = api.toolPolicy
  const inventory = { version: 1, partition: { account: "anonymous", workspace: "prj_1" }, user: { status: "ok" }, managed: { status: "ok" }, classRecords: [], invalid: { count: 0, entries: [] }, services: [] }
  api.toolPolicy = { inventory: async () => ({ ok: true as const, inventory: structuredClone(inventory), capabilities: [] }), setRecord: async () => ({ ok: true }), removeRecord: async () => ({ ok: true }), reset: async () => ({ ok: true }) }
  const now = Date.now()
  const call = (id: string, at: number) => ({ type: "tool", id, name: "github_list_repos", state: { status: "completed", input: {}, content: [{ type: "text", text: "ok" }], metadata: { codepuppyDisplay: { identity: { source: "mcp", origin: "github", name: "list_repos" }, technicalId: "github_list_repos", authority: { kind: "not-asserted" } } } }, time: { created: at - 10, ran: at, completed: at + 100 } })
  const assistant = (id: string, at: number, content: unknown[]) => ({ id, type: "assistant", time: { created: at }, agent: "build", model: { id: "m", providerID: "p" }, content })
  const session = (id: string, directory: string, updated: number) => ({ id, time: { created: updated - 1_000, updated }, location: { directory } })
  const messageReads = () => engine.calls.filter((item) => /^\/api\/session\/[^/]+\/message$/.test(item.path)).map((item) => item.path.split("/")[3])
  const sessionLists = () => engine.calls.filter((item) => item.path === "/api/session")
  const tab = (label: string) => {
    const node = qa('[data-package-detail] [role="tab"]').find((item) => item.textContent?.startsWith(label))!
    for (const type of ["pointerdown", "mousedown", "pointerup", "mouseup", "click"]) node.dispatchEvent(new MouseEvent(type, { bubbles: true, button: 0 }))
  }
  engine.state.sessions = [session("ses_other", "/tmp/other-project", now - 1_000), session("ses_here", "/tmp/hub-project-control", now - 5_000)]
  engine.state.messages = { ses_other: [assistant("m_other", now - 2_000, [call("c_other", now - 2_000)])], ses_here: [assistant("m_here", now - 6_000, [call("c_here", now - 6_000)])] }
  try {
    mount()
    openPackageManagement(entry.id)
    await waitFor(() => expect(q("[data-package-detail]")?.getAttribute("data-package-detail")).toBe(entry.id))
    const listsBefore = sessionLists().length
    tab("调用记录")
    await waitFor(() => expect(qa('[data-detail-tab="calls"] [data-call-tool]').map((node) => node.textContent)).toEqual(["list_repos"]))
    expect(qa('[data-detail-tab="calls"] [data-call-time]')).toHaveLength(1)
    // 清单里还没有这个连接器的服务:工具数不知道就不显示。
    expect(q("[data-detail-figures]")).toBeNull()
    expect(qa("[data-detail-figures] dt").map((node) => node.textContent)).not.toContain("工具")
    expect(sessionLists().slice(listsBefore).map((item) => item.query.get("directory"))).toEqual(["/tmp/hub-project-control"])
    expect(messageReads()).not.toContain("ses_other")
    // 离开这一页:挂住的那段读完之后,不再往下读别的对话。
    let release!: () => void
    messageGates.ses_a = new Promise<void>((resolve) => (release = resolve))
    engine.state.sessions = [session("ses_a", "/tmp/hub-project-control", now - 1_000), session("ses_b", "/tmp/hub-project-control", now - 3_000), session("ses_c", "/tmp/hub-project-control", now - 4_000)]
    engine.state.messages = { ses_a: [assistant("m_a", now - 1_500, [call("c_a", now - 1_500)])], ses_b: [assistant("m_b", now - 3_500, [call("c_b", now - 3_500)])], ses_c: [assistant("m_c", now - 4_500, [call("c_c", now - 4_500)])] }
    tab("工具")
    tab("调用记录")
    await waitFor(() => expect(messageReads()).toContain("ses_a"))
    tab("工具")
    release()
    await new Promise((resolve) => setTimeout(resolve, 50))
    expect(messageReads().filter((id) => id === "ses_b" || id === "ses_c")).toEqual([])
  } finally {
    api.toolPolicy = previous
    delete messageGates.ses_a
    engine.state.sessions = []
    engine.state.messages = {}
  }
})

test("#2000 left rail: four categories, an installed count, brand icons, and each item's tail read from the projection", async () => {
  reset()
  receipts = [receipt("mcp:git", "git", "mcp"), receipt("mcp:github", "github", "mcp"), receipt("mcp:blender-bridg-a91fcb0990", "blender-bridg-a91fcb0990", "mcp"), receipt("mcp:files", "files", "mcp")]
  const ready = { auth: { kind: "not_required" }, connection: { kind: "connected", toolCount: 3 }, loaded: "loaded" }
  const native = (name: string, displayName: string, state: string, operation?: string) => ({ ...statusOf(`mcp:${name}`, state, { operation, components: [mcpComponent(name, ready)] }), displayName, surface: "native" })
  projections = [native("git", "Git", "inapplicable"), native("github", "GitHub", "enabled"), native("blender-bridg-a91fcb0990", "Blender Bridge", "needs_auth"), native("files", "Files", "enabled", "reconnecting")]
  mount("connectors")
  const { ExtensionsSidebar } = await import("../src/renderer/features/extensions/index")
  const side = document.createElement("div")
  side.id = "sidebar-host"
  document.body.append(side)
  disposals.push(render(() => createComponent(ExtensionsSidebar, { projectDir: "/work/app", directory: "/work/app", onSearch: () => {} }), side))
  const item = (label: string) => qa('#sidebar-host section[aria-label="已安装扩展包"] .cs-item').find((row) => row.querySelector(".lbl")?.textContent === label)
  await waitFor(() => expect(item("Blender Bridge")?.querySelector("[data-rail-status]")?.textContent).toBe("需要登录"))
  // 四类货架(样张 #shell-hub):连接器 / 技能 / 助手 / 扩展包,分类上不挂数字;已安装段头带数量。
  expect(qa("#sidebar-host .cs-item .lbl").slice(0, 4).map((node) => node.textContent)).toEqual(["连接器", "技能", "助手", "扩展包"])
  expect(q('#sidebar-host [data-installed-count]')?.textContent).toBe("4")
  // 内部服务名不出现;已启用只有绿点(不写字);只有正在被操作的那一条转圈。
  expect(q("#sidebar-host")?.textContent).not.toContain("blender-bridg-a91fcb0990")
  expect(item("GitHub")?.querySelector("[data-rail-status='enabled'] .ui-status.only")).toBeInstanceOf(Element)
  expect(item("GitHub")?.querySelector("svg.brand, [data-brand], .ui-brand, svg")).toBeInstanceOf(Element)
  expect(item("Git")?.querySelector("[data-rail-status]")?.textContent).toBe("这个文件夹不是 Git 仓库")
  expect(qa("#sidebar-host .spin").length).toBe(1)
  expect(item("Files")?.querySelector(".spin")).toBeInstanceOf(Element)
  // 读不到已安装列表 ⇒ 原地给「重试」。
  const previous = window.api.ext.listInstalls
  let attempts = 0
  Object.assign(window.api.ext, { listInstalls: async () => { attempts++; if (attempts === 1) throw new Error("fixture: unreadable"); return { global: receipts, project: projectReceipts, warnings: [] } } })
  try {
    const failing = document.createElement("div")
    failing.id = "sidebar-failing"
    document.body.append(failing)
    disposals.push(render(() => createComponent(ExtensionsSidebar, { projectDir: "/work/app", directory: "/work/app", onSearch: () => {} }), failing))
    await waitFor(() => expect(q("#sidebar-failing")?.textContent).toContain("读不到已安装列表"))
    const retry = qa("#sidebar-failing button").find((node) => node.textContent === "重试")
    expect(retry).toBeInstanceOf(HTMLButtonElement)
    click(retry!)
    await waitFor(() => expect(q("#sidebar-failing")?.textContent).not.toContain("读不到已安装列表"))
  } finally {
    Object.assign(window.api.ext, { listInstalls: previous })
  }
})

test("#2000 left rail follows the engine like the list: a package's tail appears once the engine reports its state, without a hub refresh from main", async () => {
  reset()
  const entry = await realInstalledPackage(0)
  // 刚打开定制中心时引擎还没给出结论(投影 unknown):列表与左栏都不写状态。
  projections = [{ ...statusOf(entry.id, "unknown"), displayName: entry.presentation!.displayName! }]
  const server = serverInfoFor({ baseUrl: "http://127.0.0.1:4096", fetch: engine.fetch, auth: windowAuth })
  mount("connectors")
  const { ExtensionsSidebar } = await import("../src/renderer/features/extensions/index")
  const side = document.createElement("div")
  side.id = "sidebar-host"
  document.body.append(side)
  // #2000 item 21 (K2):窗口正在看的目录(这里在首页)。
  disposals.push(render(() => createComponent(ExtensionsSidebar, { server: () => server, directory: windowFolder(), onSearch: () => {} }), side))
  const railItem = () => qa('#sidebar-host section[aria-label="已安装扩展包"] .cs-item').find((row) => row.querySelector(".lbl")?.textContent === entry.presentation!.displayName!)
  await waitFor(() => expect(railItem()).toBeInstanceOf(HTMLElement))
  await waitFor(() => expect(q(`[data-installed-package="${entry.id}"]`)).toBeInstanceOf(HTMLElement))
  // 让两边的引擎事件流都接上。
  await new Promise((resolve) => setTimeout(resolve, 50))
  expect(railItem()!.querySelector("[data-rail-status]")).toBeNull()
  // 引擎报告连接器要登录(只走引擎事件流,main 没有另发 hub 变更):列表跟着重读,左栏也必须是同一个词。
  // #2000 item 21:报告来自窗口正在看的目录(别的目录的事件不让定制中心重读)。
  projections = [{ ...statusOf(entry.id, "needs_auth"), displayName: entry.presentation!.displayName! }]
  engine.push({ type: "mcp.status.changed", location: { directory: windowFolder() }, data: { server: entry.entries[0]!.sourceName } })
  await waitFor(() => expect(q(`[data-installed-package="${entry.id}"] [data-status-word]`)?.textContent).toBe("需要登录"))
  await waitFor(() => expect(railItem()?.querySelector("[data-rail-status]")?.textContent, "左栏没跟着引擎的状态变化").toBe("需要登录"))
})

// #2000 item 21, Codex review of 86e9357844 (finding 7): the left rail of the Customization Center read main's status with the
// session/draft folder, so on home with no folder (main falls back to the default folder and reads the engine for it), and it
// re-read on every folder's connector event and every folder's shutdown.
test("#2000 item 21 left rail reads only the folder the window shows: nothing before it is resolved; other folders' events read nothing", async () => {
  reset()
  const entry = await realInstalledPackage(0)
  projections = [{ ...statusOf(entry.id, "unknown"), displayName: entry.presentation!.displayName! }]
  const server = serverInfoFor({ baseUrl: "http://127.0.0.1:4096", fetch: engine.fetch, auth: windowAuth })
  const [folder, setFolder] = createSignal<string | undefined>(undefined)
  const { ExtensionsSidebar } = await import("../src/renderer/features/extensions/index")
  const side = document.createElement("div")
  side.id = "sidebar-host"
  document.body.append(side)
  const sidebarProps = { server: () => server, onSearch: () => {}, get directory() { return folder() } } as Parameters<typeof ExtensionsSidebar>[0]
  disposals.push(render(() => createComponent(ExtensionsSidebar, sidebarProps), side))
  const railItem = () => qa('#sidebar-host section[aria-label="已安装扩展包"] .cs-item').find((row) => row.querySelector(".lbl")?.textContent === entry.presentation!.displayName!)
  await waitFor(() => expect(railItem()).toBeInstanceOf(HTMLElement))
  await new Promise((resolve) => setTimeout(resolve, 50))
  expect(statusQueries.length, "no status read before the window's folder is known").toBe(0)

  setFolder("/work/app")
  await waitFor(() => expect(statusQueries).toEqual(["/work/app"]))
  engine.push({ type: "mcp.status.changed", location: { directory: "/work/other" }, data: {} })
  engine.push({ type: "location.shutdown", location: { directory: "/work/other" }, data: {} })
  await new Promise((resolve) => setTimeout(resolve, 80))
  expect(statusQueries, "another folder's events read nothing").toEqual(["/work/app"])

  projections = [{ ...statusOf(entry.id, "needs_auth"), displayName: entry.presentation!.displayName! }]
  engine.push({ type: "mcp.status.changed", location: { directory: "/work/app" }, data: {} })
  await waitFor(() => expect(railItem()?.querySelector("[data-rail-status]")?.textContent).toBe("需要登录"))
  expect(statusQueries).toEqual(["/work/app", "/work/app"])
})

test("#2000 install: only the clicked card shades with 正在安装; a missing key opens the key dialog over the catalog; cancel leaves 待配置 + 填写密钥", async () => {
  reset()
  const sample = catalogFixture().usable.find(item => item.manifest.id === "package:github-official")!.manifest
  const viewOf = (catalogId: string, displayName: string): CatalogPackageViewV1 => ({
    catalogId,
    verdict: "compatible",
    action: packageActionForReason("package-prerequisite-required"),
    components: [{ componentId: catalogId.replace("package:", "mcp:"), role: "root", required: true, included: true, skipReasonCode: null }],
    prerequisites: { status: "required-action", items: [{ prerequisiteId: `${catalogId.replace("package:", "mcp:")}#TOKEN`, label: "TOKEN", required: true }] },
    presentation: { ...sample.presentation, displayName, description: sample.description ?? "", version: sample.version! },
  })
  remoteCatalog = { source: "remote", catalog: { version: (bundledCatalog as { version: string }).version, entries: (bundledCatalog as { entries: unknown[] }).entries, packages: [viewOf("package:github-official", "GitHub"), viewOf("package:other-tool", "Other Tool")] } }
  projections = []
  let release!: () => void
  installPending = new Promise((resolve) => (release = resolve))
  mount("connectors")
  const card = (id: string) => q(`[data-package-card='${id}']`)
  await waitFor(() => expect(card("package:other-tool")).toBeInstanceOf(HTMLElement))
  // 样张 #hub-stage-install:装上的那一张留在目录里它原来的位置,不挪去别的组。
  const placeOf = (id: string) => { const node = q(`[data-package-card='${id}'], [data-installed-package='${id}']`)!; return [node.closest("[data-group]")?.getAttribute("data-group"), [...node.parentElement!.children].indexOf(node)] }
  const before = placeOf("package:github-official")
  click(q("button[data-iact]", card("package:github-official")!))
  await waitFor(() => expect(calls.installPackage).toEqual(["package:github-official"]))
  // 只有被点的那一张进入安装:加深底色,按钮的位置是「正在安装」。
  await waitFor(() => expect(card("package:github-official")?.hasAttribute("data-busy")).toBe(true))
  expect(q("[data-installing]", card("package:github-official")!)?.textContent).toBe("正在安装")
  expect(card("package:other-tool")?.hasAttribute("data-busy")).toBe(false)
  expect(q("[data-installing]", card("package:other-tool")!)).toBeNull()
  expect(q("button[data-iact]", card("package:other-tool")!)).toBeInstanceOf(HTMLButtonElement)
  // main 装好:缺密钥(投影 needs_config)。
  installedPackages = [{ packageId: "package:github-official", installedGraphDigest: "sha256:" + "d".repeat(64), displayName: "GitHub", rootComponentName: "github", version: "1.0.0", origin: "catalog", desiredState: "enabled", components: [{ componentId: "mcp:github-official", kind: "mcp", name: "github", required: true, desiredState: "enabled" }] }]
  const missing = { auth: { kind: "needs_api_key", missingKeys: [{ id: "mcp:github-official#TOKEN", label: "TOKEN" }] }, connection: { kind: "not_applicable" }, loaded: "loaded" }
  projections = [{ ...statusOf("package:github-official", "needs_config", { actions: ["configure", "get_api_key"], components: [mcpComponent("github", missing)] }), readiness: missing, displayName: "GitHub" }]
  release()
  // 密钥框开在目录之上:不跳到管理页。
  await waitFor(() => expect(q("[data-stage-api-key='package:github-official']")).toBeInstanceOf(HTMLElement))
  expect(document.body.textContent).toContain("配置 GitHub 密钥")
  expect(q("[data-stage-api-key] input[type='password']")).toBeInstanceOf(HTMLInputElement)
  expect(q("[data-package-detail]")).toBeNull()
  expect(card("package:other-tool")).toBeInstanceOf(HTMLElement)
  // 取消:落到「待配置」,「填写密钥」就在卡上。
  click(q("[data-stage-cancel]"))
  await waitFor(() => expect(q("[data-stage-api-key]")).toBeNull())
  const row = () => q("[data-installed-package='package:github-official']")
  await waitFor(() => expect(q("[data-status-word]", row()!)?.textContent).toBe("待配置"))
  expect(q("[data-package-stage-action='configure']", row()!)?.textContent).toBe("填写密钥")
  expect(placeOf("package:github-official")).toEqual(before)
  expect(q("[data-group='installed']")).toBeNull()
  click(q("[data-package-stage-action='configure']", row()!))
  await waitFor(() => expect(q("[data-stage-api-key='package:github-official']")).toBeInstanceOf(HTMLElement))
  expect(q("[data-package-detail]")).toBeNull()
})

// 样张 #shell-hub / #hub-stage-install:连接器页只有目录分组;目录里列着的已装项在它的分类里原位显示(名称、状态与 ⋯),
// 目录里没有位置的(自己添加的)才在「已安装」组里。
test("#2000 an installed catalog connector stays in its catalog group; only what the catalog does not list sits under 已安装", async () => {
  reset()
  receipts = twoConnectors()
  mount("connectors")
  const groupOf = (selector: string) => q(selector)?.closest("[data-group]")?.getAttribute("data-group")
  await waitFor(() => expect(q("[data-installed-row='mcp:markitdown']")).toBeInstanceOf(HTMLElement))
  expect(groupOf("[data-installed-row='mcp:markitdown']")).toBe("office")
  expect(q("[data-entry='mcp:markitdown']")).toBeNull()
  expect(q("[data-installed-row='mcp:markitdown'] [data-more]")).toBeInstanceOf(HTMLElement)
  expect(groupOf("[data-installed-row='mcp:notes-mcp']")).toBe("installed")
  expect(qa("[data-group='installed'] [data-installed-row]").map((node) => node.getAttribute("data-installed-row"))).toEqual(["mcp:notes-mcp"])
})

// #2000 UX-13:「系统」里的确认与编辑都在应用内的对话框里,不弹系统框;出厂技能都显示中文名。
test("#2000 built-ins: disabling build and restoring defaults ask in an in-app dialog, overrides edit in a dialog, factory skills have plain names", async () => {
  reset()
  factorySkillIds = ["skill-creator", "codepuppy-diagnostics"]
  builtinConfirm = ["build"]
  const nativeConfirms: unknown[] = []
  const originalConfirm = window.confirm
  window.confirm = ((message?: string) => {
    nativeConfirms.push(message)
    return true
  }) as typeof window.confirm
  try {
    mount("skills")
    await waitFor(() => expect(q("[data-factory-skill='codepuppy-diagnostics']")).toBeInstanceOf(HTMLElement))
    expect(q("[data-factory-skill='codepuppy-diagnostics'] b")!.textContent).toBe("故障诊断")
    expect(q("[data-factory-skill='skill-creator'] b")!.textContent).toBe("技能创建助手")

    // 命令「自定义」:对话框里写模板,保存才写治理。
    await waitFor(() => expect(q("[data-builtin-command='init']")).toBeInstanceOf(HTMLElement))
    await openMenu(q("[data-builtin-command='init'] [data-more]"))
    click(q("[data-menu-item='override']"))
    await waitFor(() => expect(q('.ui-dialog textarea')).toBeInstanceOf(HTMLElement))
    expect(q('.ui-dialog')!.textContent).toContain("自定义 /init")
    const area = q<HTMLTextAreaElement>('.ui-dialog textarea')!
    area.value = "整理这个项目的说明"
    area.dispatchEvent(new Event("input", { bubbles: true }))
    click(q('.ui-dialog [data-gov-save]'))
    await waitFor(() => expect(calls.builtinApply).toHaveLength(1))
    expect((calls.builtinApply[0] as { commands: { override: Record<string, unknown> } }).commands.override.init).toEqual({ template: "整理这个项目的说明" })
    await waitFor(() => expect(q('.ui-dialog')).toBeNull())

    // 停用 build:先在应用内问,点「禁用」才写治理(并带上已确认)。
    click(q("[data-tab='agents']"))
    await waitFor(() => expect(q("[data-builtin-agent='build']")).toBeInstanceOf(HTMLElement))
    await openMenu(q("[data-builtin-agent='build'] [data-more]"))
    click(q("[data-menu-item='disable']"))
    await waitFor(() => expect(q('.ui-dialog')).toBeInstanceOf(HTMLElement))
    expect(q('.ui-dialog')!.textContent).toContain("禁用 build？")
    expect(calls.builtinApply).toHaveLength(1)
    const confirmIn = () => [...document.querySelectorAll<HTMLButtonElement>('.ui-dialog button')].find((button) => button.textContent === "禁用" || button.textContent === "恢复默认设置")
    click(confirmIn()!)
    await waitFor(() => expect(calls.builtinApply).toHaveLength(2))
    expect((calls.builtinApply[1] as { agents: { disable: string[] } }).agents.disable).toEqual(["build"])
    expect(calls.builtinConfirmed[1]).toBe(true)
    await waitFor(() => expect(q('.ui-dialog')).toBeNull())

    // 恢复默认:同样在应用内问(0.3.7 r2:没有名单模式条,在内置助手的「⋯」里)。
    await openMenu(q("[data-builtin-agent='build'] [data-more]"))
    click(q("[data-menu-item='reset']"))
    await waitFor(() => expect(q('.ui-dialog')!.textContent).toContain("恢复全部内置功能的默认设置？"))
    expect(calls.builtinReset).toBe(0)
    click(confirmIn()!)
    await waitFor(() => expect(calls.builtinReset).toBe(1))
    expect(nativeConfirms).toEqual([])
  } finally {
    window.confirm = originalConfirm
  }
})

// #2000 UX-13:管理页上重连没成说「没有连上」,不说成授权失败;「复制诊断码」复制后在按钮上回一句;助手详情不露英文枚举。
test("#2000 detail: a failed 重连 says it could not connect, 复制诊断码 confirms on the button, agent facts are plain words", async () => {
  reset()
  const entry = await realInstalledPackage(0)
  const disconnected = { auth: { kind: "authenticated" }, connection: { kind: "disconnected", canReconnect: true }, loaded: "loaded" }
  projections = [{ ...statusOf(entry.id, "authorized_disconnected", { actions: ["reconnect", "reauthorize"], components: [mcpComponent("github", disconnected)] }), readiness: disconnected, displayName: "GitHub" }]
  reconnectOk = false
  const copiedTexts: string[] = []
  const clipboard = Object.getOwnPropertyDescriptor(navigator, "clipboard")
  Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText: async (text: string) => void copiedTexts.push(text) } })
  try {
    mount()
    await managePackage(entry.id)
    const reconnect = () => q<HTMLButtonElement>("[data-connector] [data-detail-test-connection]")
    await waitFor(() => expect(reconnect()).toBeInstanceOf(HTMLButtonElement))
    click(reconnect())
    await waitFor(() => expect(q("[data-stage-error]")?.textContent).toBe("没有连上，请稍后再试"))
    expect(document.body.textContent).not.toContain("登录没有完成")

    const rejected = { auth: { kind: "client_config_error", code: "unrecognized_client_id", message: "client not registered" }, connection: { kind: "not_applicable" }, loaded: "loaded" }
    projections = [{ ...statusOf(entry.id, "error", { actions: ["reset_auth", "retry", "copy_diagnostic"], components: [mcpComponent("github", rejected)] }), readiness: rejected, displayName: "GitHub" }]
    refreshHub()
    await waitFor(() => expect(q("[data-connector] [data-package-login]")).toBeInstanceOf(HTMLButtonElement))
    click(q("[data-connector] [data-package-login]"))
    const copy = () => q<HTMLButtonElement>("[data-stage-copy-diagnostic]")
    await waitFor(() => expect(copy()?.textContent).toBe("复制诊断码"))
    click(copy())
    await waitFor(() => expect(copy()?.textContent).toBe("诊断码已复制"))
    expect(copiedTexts).toEqual(["unrecognized_client_id: client not registered"])
  } finally {
    if (clipboard) Object.defineProperty(navigator, "clipboard", clipboard)
    else delete (navigator as { clipboard?: unknown }).clipboard
  }

  // 助手详情:模式与权限动作是中文词。
  reset()
  mount("agents")
  await waitFor(() => expect(q("[data-own-agent='docs-writer']")).toBeInstanceOf(HTMLElement))
  click(q("[data-own-agent='docs-writer']"))
  await waitFor(() => expect(document.body.textContent).toContain("由其它助手调用"))
  expect(document.body.textContent).not.toContain("subagent")
  expect(document.body.textContent).toContain("每次使用前问你")
  expect([...document.querySelectorAll("[data-action]")].map((node) => node.textContent)).not.toContain("ask")
})

// #2000(Gemini UX-01):在技能 / 助手页搜索,本页已装的条目和「系统」里的出厂技能(按中文名)仍能搜到;跨页结果照旧接在下面。
test("#2000 search lists this page's installed, catalog and built-in matches first, by their shown names; other pages and sources follow", async () => {
  reset()
  receipts = [receipt("skill:conventional-commits", "conventional-commits", "skill")]
  inventoryRows = [inventoryRow("skill:conventional-commits", "conventional-commits", "skill", "enabled")]
  factorySkillIds = ["skill-creator", "codepuppy-diagnostics"]
  const previous = window.api.ext.sourcesSearch
  Object.assign(window.api.ext, { sourcesSearch: async (query: string) => ({ searchId: "page-search", query, sources: [], candidates: [] }) })
  try {
    mount("skills")
    await waitFor(() => expect(q("[data-installed-row='skill:conventional-commits']")).toBeInstanceOf(HTMLElement))
    const input = q<HTMLInputElement>('input[type="search"]')!
    expect(input.placeholder).toBe("搜索技能")
    const search = (query: string) => { input.value = query; input.dispatchEvent(new Event("input", { bubbles: true })) }
    search("conventional")
    await waitFor(() => expect(q("[data-page-search-results='skills'] [data-installed-row='skill:conventional-commits']")).toBeInstanceOf(HTMLElement))
    // 本页的结果排在各来源的结果之前。
    await waitFor(() => expect(q("[data-source-results]")).toBeInstanceOf(HTMLElement))
    expect(q("[data-page-search-results]")!.compareDocumentPosition(q("[data-source-results]")!) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy()
    // 目录里这一页的条目。
    const catalogSkill = (bundledCatalog as { entries: { id: string; type: string; name: string; displayName: string }[] }).entries.find((entry) => entry.type === "skill" && entry.id !== "skill:conventional-commits" && !factorySkillIds.includes(entry.name))!
    search(catalogSkill.displayName)
    await waitFor(() => expect(q(`[data-page-search-results='skills'] [data-entry='${catalogSkill.id}']`)).toBeInstanceOf(HTMLElement))
    // 「系统」里应用自带的命令。
    search("init")
    await waitFor(() => expect(q("[data-builtin-search] [data-builtin-command='init']")).toBeInstanceOf(HTMLElement))
    expect(q("[data-builtin-command='review']")).toBeNull()
    expect(q(".codepuppy-gov-bar")).toBeNull()
    search("故障")
    await waitFor(() => expect(q("[data-page-search-results='skills'] [data-factory-skill='codepuppy-diagnostics'] b")?.textContent).toBe("故障诊断"))
    expect(q("[data-installed-row='skill:conventional-commits']")).toBeNull()
    await Bun.sleep(300) // the source query is debounced by 250 ms; a page match is a match, not 「没有匹配」.
    expect(document.body.textContent).not.toContain(zh["codepuppy.ext.sourceNoMatches"])
    // 助手页:自建助手在本页的结果里,只列一次。
    click(q("[data-tab='agents']"))
    search("docs")
    await waitFor(() => expect(qa("[data-own-agent='docs-writer']")).toHaveLength(1))
    expect(q("[data-page-search-results='agents'] [data-own-agent='docs-writer']")).toBeInstanceOf(HTMLElement)
    expect(input.placeholder).toBe("搜索助手")
    // 「系统」里应用自带的助手。
    search("build")
    await waitFor(() => expect(q("[data-builtin-search] [data-builtin-agent='build']")).toBeInstanceOf(HTMLElement))
  } finally { Object.assign(window.api.ext, { sourcesSearch: previous }) }
})

// Codex 审查 #2000-2:同一个包装在所有项目(已就绪)与当前项目(缺密钥)—— 点项目那一行的「填写密钥」,对话框为项目那一份打开,存进那一份。
test("#2000 填写密钥 on the current project's copy opens the key dialog for that copy, not the ready all-projects copy", async () => {
  reset()
  pathname = hrefFor.directory("/work/app")
  const hash = "a".repeat(64)
  const base = { installedGraphDigest: "sha256:" + "d".repeat(64), displayName: "GitHub", rootComponentName: "github", version: "1.0.0", origin: "catalog" as const, desiredState: "enabled" as const, components: [{ componentId: "mcp:github-official", kind: "mcp" as const, name: "github", required: true, desiredState: "enabled" as const }] }
  installedPackages = [{ ...base, packageId: "package:github-official" }, { ...base, packageId: "package:github-official", effect: { kind: "project", projectPath: "/work/app", projectPathHash: hash } }]
  const ready = { auth: { kind: "not_required" }, connection: { kind: "connected", toolCount: 3 }, loaded: "loaded" }
  const missing = { auth: { kind: "needs_api_key", missingKeys: [{ id: "mcp:github-official#TOKEN", label: "TOKEN" }] }, connection: { kind: "not_applicable" }, loaded: "loaded" }
  projections = [
    { ...statusOf("package:github-official", "enabled", { actions: ["reconnect", "details"], components: [mcpComponent("github", ready)] }), readiness: ready, displayName: "GitHub" },
    { ...statusOf("package:github-official", "needs_config", { actions: ["configure", "get_api_key"], components: [mcpComponent("github", missing)] }), scopeKey: hash, readiness: missing, displayName: "GitHub" },
  ]
  mount("connectors")
  const configure = () => q<HTMLButtonElement>("[data-installed-package='package:github-official'] [data-package-stage-action='configure']")
  await waitFor(() => expect(configure()).toBeInstanceOf(HTMLButtonElement))
  click(configure())
  await waitFor(() => expect(q("[data-stage-api-key='package:github-official']")).toBeInstanceOf(HTMLElement))
  const input = q<HTMLInputElement>("[data-stage-api-key] input")!
  input.value = "tok-project"
  input.dispatchEvent(new Event("input", { bubbles: true }))
  await waitFor(() => expect(q<HTMLButtonElement>("[data-stage-save]")?.disabled).toBe(false))
  q<HTMLButtonElement>("[data-stage-save]")!.click()
  await waitFor(() => expect(credentialSaves).toHaveLength(1))
  expect(credentialSaves[0]).toMatchObject({ packageId: "package:github-official", scopeKey: hash })
})

// Codex 审查 #2000-3:自己加的连接器(目录里没有)启动失败 —— 行上不能是点了没反应的「查看」,而是投影给的「重试」,点了真的重启。
test("#2000 a connector the user added (not in the catalog) that failed to start offers 重试, which restarts it", async () => {
  reset()
  receipts = [receipt("mcp:my-server", "my-server", "mcp")]
  mcpStates["my-server"] = { status: "failed", error: "[codepuppy:spawn_failed] exited" }
  const failed = { auth: { kind: "not_required" }, connection: { kind: "not_applicable" }, loaded: "failed" }
  projections = [{ ...statusOf("mcp:my-server", "error", { actions: ["details", "retry"], components: [mcpComponent("my-server", failed)] }), readiness: failed, displayName: "my-server", surface: "native" }]
  mount()
  const row = () => q("[data-installed-row='mcp:my-server']")!
  const button = () => q<HTMLButtonElement>("[data-managed-action]", row())
  await waitFor(() => expect(button()?.textContent).toBe("重试"))
  expect(q("[data-status-word]", row())?.textContent).toBe("未能启用")
  click(button())
  await waitFor(() => expect(reconnects).toEqual([{ packageId: "mcp:my-server", scopeKey: "" }]))
})

// Component layer: the approved r1 connector examples use our main-owned wire contracts, not MCP schemas.
test("r1 multi-connector tabs keep four auth modes, clicked credentials and grouped permission controls independent", async () => {
  reset()
  const entry = await realInstalledPackage(0)
  const base = installedPackages[0]!.components.find(item => item.kind === "mcp")!
  const nodes = [
    { ...base, name: "market", componentId: "mcp:market" },
    ...["news", "research", "pitchbook", "wind"].map(name => ({ ...base, componentId: "mcp:" + name, name, desiredState: name === "wind" ? "disabled" as const : "enabled" as const })),
    { ...base, kind: "skill", componentId: "skill:report", name: "report" },
    { ...base, kind: "agent", componentId: "agent:analyst", name: "analyst" },
  ]
  installedPackages[0] = { ...installedPackages[0]!, components: nodes }
  const component = (name: string, displayName: string, authKind: string, auth: object, connected = false, enabled = true) => ({ componentId: "mcp:" + name, name, kind: "mcp", displayName, shortDescription: "为研究提供结构化数据", enabled, authKind, auth, loaded: "loaded", connection: connected ? { kind: "connected", toolCount: 2 } : { kind: "not_applicable" }, ...(name === "wind" ? { waitingAppName: "金融终端" } : {}), tools: name === "market" ? [{ name: "quote", title: "查询行情", description: "获取最新市场行情", risk: "mid" }, { name: "remove", title: "删除列表", description: "移除保存的列表", risk: "high" }] : [] })
  const components = [component("market", "市场行情", "none", { kind: "not_required" }, true), component("news", "财经快讯", "secret", { kind: "needs_api_key", missingKeys: [{ id: "NEWS_TOKEN", label: "快讯访问令牌" }] }), component("research", "研究平台", "oauth", { kind: "needs_auth" }), component("pitchbook", "投研数据", "oauth", { kind: "needs_auth" }), component("wind", "本机终端", "local-app", { kind: "not_required" }, false, false)]
  projections = [statusOf(entry.id, "enabled", { components })]
  packageAuthorizationItems = [{ kind: "secret", componentId: "mcp:news", prerequisiteId: "NEWS_TOKEN", serviceName: "news", label: "快讯访问令牌", saved: false, helpUrl: "https://example.com/token" }, ...["research", "pitchbook"].map(name => ({ kind: "mcp-oauth", componentId: "mcp:" + name, prerequisiteId: name + "#oauth", serviceName: name, label: name, required: true, authenticated: false, status: "needs_auth" }))]
  const api = window.api
  const previous = api.toolPolicy
  const originalCapabilities = api.ext.installedCapabilities
  const digest = "sha256:" + "a".repeat(64)
  api.toolPolicy = { inventory: async () => ({ ok: true, capabilities: [], inventory: { version: 1, partition: { account: "anonymous", workspace: "user-global" }, user: { status: "ok" }, managed: { status: "ok" }, classRecords: [], invalid: { count: 0, entries: [] }, services: [{ source: "mcp", origin: "market", class: "third-party-mcp", authority: { kind: "not-asserted" }, bindingDigest: digest, tools: ["quote", "remove"].map(name => ({ canonical: "mcp:market:" + name, identity: { source: "mcp", origin: "market", name }, technicalId: name, authority: { kind: "not-asserted" }, bindingDigest: digest, newlyDiscovered: false, effective: { state: "ask", action: "ask", reason: { kind: "default", class: "third-party-mcp" } } })) }] } }), setRecord: async () => ({ ok: true }), removeRecord: async () => ({ ok: true }), reset: async () => ({ ok: true }) }
  api.ext.installedCapabilities = async () => ({ packageId: entry.id, scope: "global", presentation: { displayName: "金融投研", version: "1.2.0", license: "Apache-2.0" }, cloudEntries: [], secretNeeds: [], components: nodes.map(node => ({ ...node, kind: node.kind as "mcp" | "skill" | "agent", displayName: node.name === "report" ? "财报速读" : node.name === "analyst" ? "投研助手" : node.name, shortDescription: "为研究提供结构化数据" })) })
  try {
    pathname = hrefFor.directory("/tmp/hub-project-control")
    mount()
    await managePackage(entry.id)
    expect(qa('[data-package-detail] [role="tablist"]')).toHaveLength(1)
    expect(qa('[data-package-detail] [role="tab"]').map(node => node.textContent)).toEqual(["连接器5", "工具2", "技能1", "助手1", "调用记录"])
    expect(q("[data-detail-status]")?.textContent).toBe("部分就绪 1 / 4 个连接器可用")
    expect(qa("[data-connector]")).toHaveLength(5)
    for (const word of ["免授权", "API 令牌", "网页登录", "本机应用"]) expect(q('[data-detail-tab="connectors"]')?.textContent).toContain(word)
    click(q('[data-connector="mcp:news"] [data-package-secret]'))
    await waitFor(() => expect(q(".ui-dialog")?.textContent).toContain("快讯访问令牌"))
    expect(q(".ui-dialog")?.classList.contains("is-sm")).toBe(true)
    expect(q("[data-get-api-key]")?.textContent).toBe("去获取密钥")
    const token = q<HTMLInputElement>('[data-stage-api-key] input[type="password"]')!
    token.value = "fixture-news-token"
    token.dispatchEvent(new Event("input", { bubbles: true }))
    click(q("[data-stage-save]"))
    await waitFor(() => expect(credentialSaves.at(-1)).toEqual({ packageId: entry.id, scopeKey: "", componentId: "mcp:news", values: { NEWS_TOKEN: "fixture-news-token" } }))
    await waitFor(() => expect(q("[data-stage-api-key]")).toBeNull())
    click(q('[data-connector="mcp:pitchbook"] [data-package-login]'))
    await waitFor(() => expect(q(".ui-dialog")?.textContent).toContain("投研数据"))
    expect(q(".ui-dialog")?.textContent).not.toContain("研究平台")
    click(q("[data-stage-cancel]"))
    await waitFor(() => expect(prerequisiteCancels.at(-1)).toEqual({ packageId: entry.id, scopeKey: "", componentId: "mcp:pitchbook" }))
    await waitFor(() => expect(q("[data-stage-oauth]")).toBeNull())
    await openDetailTab("工具")
    await waitFor(() => expect(qa(".package-tools tr.grp")).toHaveLength(5))
    expect(qa(".package-tools [data-tools-row]").map(node => node.textContent)).toEqual(["查询行情", "删除列表"])
    expect(qa(".package-tools .ui-risk").map(node => node.textContent)).toEqual(["修改", "高危"])
    expect(q(".package-tools .ui-table-bar")?.textContent).not.toContain("整组默认")
    expect(qa(".package-tools .package-tool-permission .ui-select").every(node => node.style.width === "128px")).toBe(true)
    expect(q(".package-tools")?.textContent).toContain("已停用")
    expect(q(".package-tools .package-tool-permission")?.textContent).toContain("默认（询问）")
    await openDetailTab("技能")
    expect(qa("[data-package-component-name]").map(node => node.textContent)).toEqual(["report"])
    expect(q('[data-detail-tab="skills"]')?.textContent).toContain("财报速读")
    expect(q('[data-detail-tab="skills"] [data-connector]')).toBeNull()
    expect(qa('[role="tab"][aria-selected="true"]').map(node => node.textContent)).toEqual(["技能1"])
    await openDetailTab("助手")
    expect(q('[data-detail-tab="agents"]')?.textContent).toContain("投研助手")
    await openDetailTab("连接器")
    const signedIn = components.map((component, index) => index === 3 ? { ...component, auth: { kind: "authenticated", accountLabel: "research@example.com" }, connection: { kind: "connected", toolCount: 0 } } : { ...component })
    projections = [{ ...statusOf(entry.id, "enabled", { components: signedIn }), revision: 2 }]
    refreshHub()
    await waitFor(() => expect(q('[aria-label="投研数据账户操作"]')).toBeInstanceOf(HTMLElement))
    q('[aria-label="投研数据账户操作"]')!.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, cancelable: true, button: 0, pointerType: "mouse" }))
    await waitFor(() => expect(qa('[role="menuitem"]').some(node => node.textContent?.includes("退出登录"))).toBe(true))
    const logout = qa('[role="menuitem"]').find(node => node.textContent?.includes("退出登录"))!
    logout.dispatchEvent(new PointerEvent("pointerup", { bubbles: true, button: 0, pointerType: "mouse" }))
    click(logout)
    await waitFor(() => expect(oauthResets).toEqual([{ packageId: entry.id, scopeKey: "", componentId: "mcp:pitchbook" }]))
    const toggle = q<HTMLInputElement>('[data-connector="mcp:wind"] input')!
    toggle.click()
    await waitFor(() => expect(calls.setInstallState.at(-1)).toMatchObject({ type: "mcp", name: "wind", scope: "global", state: "enabled" }))
    projections = [{ ...statusOf(entry.id, "enabled", { components: components.map(component => ({ ...component, enabled: false })) }), revision: 3 }]
    refreshHub()
    await waitFor(() => expect(q("[data-detail-status]")?.textContent).toBe("全部停用"))
    expect(q("[data-detail-status] .ui-status")?.getAttribute("data-status")).toBe("idle")
  } finally { api.toolPolicy = previous; api.ext.installedCapabilities = originalCapabilities }
})

// Component integration: actual Langfuse userConfig conversion supplies the root secret and options.
test("package options and root secrets stay discoverable without a connector or settings tab", async () => {
  reset()
  const { captureStandardFixture } = await import("../test-fixtures/plugin-helper/fixture")
  const { convertPluginTree } = await import("@codepuppy/kernel")
  const capture = await captureStandardFixture("claude:langfuse-observability")
  const converted = await convertPluginTree(capture, { id: "claude:langfuse-observability", ownership: { authored: "recorded upstream", curated: false, distributed: "third-party", supportTier: "community" } })
  expect(converted.package.entries.some(entry => entry.kind === "mcp")).toBe(false)
  const root = converted.package.secrets.find(need => need.componentId === "$package")!
  expect(root).toBeDefined()
  const entry = await realInstalledPackage(0)
  projections = [statusOf(entry.id, "enabled")]
  installedPackages[0] = { ...installedPackages[0]!, components: [{ componentId: "skill:observability", kind: "skill", name: "observability", required: true, desiredState: "enabled" }] }
  packageAuthorizationItems = [
    { kind: "secret", componentId: "$package", prerequisiteId: root.id, label: root.label, saved: false },
    { kind: "secret", componentId: "$package", prerequisiteId: "optional-token", label: "可选令牌", optional: true, saved: false },
    { kind: "option", componentId: "$package", prerequisiteId: "base-url", label: "服务地址", type: "string", sensitive: false, required: false, configured: true, value: "https://cloud.langfuse.com" },
  ]
  mount("skills")
  await managePackage(entry.id)
  expect(qa('[data-package-detail] [role="tab"]').some(tab => tab.textContent === "设置")).toBe(false)
  expect(q("[data-package-options-required]")?.textContent).toContain("配置选项")
  click(q("[data-package-options]"))
  await waitFor(() => expect(q("[data-stage-api-key]")).toBeInstanceOf(HTMLElement))
  expect(q(".ui-dialog")?.textContent).toContain("服务地址")
  const input = q<HTMLInputElement>('[data-stage-api-key] input[type="password"]')!
  input.value = "langfuse-root-token"
  input.dispatchEvent(new Event("input", { bubbles: true }))
  expect(q<HTMLButtonElement>("[data-stage-save]")?.disabled).toBe(false)
  click(q("[data-stage-save]"))
  await waitFor(() => expect(credentialSaves.at(-1)).toEqual({ packageId: entry.id, scopeKey: "", values: { [root.id]: "langfuse-root-token" } }))
  await waitFor(() => expect(q("[data-stage-api-key]")).toBeNull())
  openPackageManagement(entry.id, "skills", undefined, "prompt_api_key")
  await waitFor(() => expect(q("[data-stage-api-key]")).toBeInstanceOf(HTMLElement))
  click(q("[data-stage-cancel]"))
  await waitFor(() => expect(q("[data-stage-api-key]")).toBeNull())
})


// ── 0.3.7 r2 四频道与技能 / 助手详情(已批样张 `docs/design/2026-12-10-037-ux-frames/frames.html`
//    #hub-skills-list / #hub-agents-list / #hub-skill-detail / #hub-agent-detail)──────────────────────────────
async function financeFixture() {
  const fs = await import("node:fs")
  const os = await import("node:os")
  const path = await import("node:path")
  const root = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "hub-finance-")))
  fs.mkdirSync(path.join(root, "skills/filing/scripts"), { recursive: true })
  fs.writeFileSync(path.join(root, "skills/filing/SKILL.md"), "---\nname: filing\n---\nbody\n")
  fs.writeFileSync(path.join(root, "skills/filing/scripts/parse.py"), "print(1)\n")
  const invocation = (extra: Record<string, unknown> = {}) => ({ fork: false, userInvocable: true, implicitInvocation: true, allowedTools: [], deniedTools: [], arguments: [], argumentSyntax: "claude", paths: [], preloadSkills: [], ...extra })
  entityRows = [{
    manifest: { id: "package:finance", name: "finance", presentation: { displayName: "金融投研" } },
    scope: "global", scopeKey: "", root, enabled: true,
    entries: [
      { hostName: "filing", enabled: true, entry: {
        id: "s1", kind: "skill", sourcePath: "skills/filing/SKILL.md", sourceName: "filing", directory: "skills/filing",
        instruction: ["---\nname: filing\ndescription: 读最近四个季度的财报\n---\n## 步骤\n运行 ", { binding: "skillDir" }, "/scripts/parse.py,令牌 ", { secret: "API_TOKEN" }, "\n"],
        invocation: invocation({ allowedTools: [{ tool: "mcp__market__get_financials" }], availableTools: [{ tool: "Bash", pattern: "python3 *" }] }),
        display: { displayName: "财报速读" }, dependencies: [], mcpDependencies: ["market"],
      } },
      { hostName: "analyst", enabled: true, entry: {
        id: "a1", kind: "agent", sourcePath: "agents/analyst.md", sourceName: "analyst",
        instruction: ["---\ndescription: 拆解研究问题\n---\n## 角色\n你是投研分析师:把问题拆成可以核对的研究步骤。\n"],
        invocation: invocation({ model: { alias: "sonnet" }, effort: "high", memory: "project", allowedTools: [{ tool: "Read" }], deniedTools: [{ tool: "Bash" }], availableTools: [{ tool: "Read" }, { tool: "Edit" }], preloadSkills: ["filing"] }),
        display: { displayName: "投研分析师" },
      } },
      { hostName: "finance-market", enabled: true, entry: { id: "m1", kind: "mcp", sourcePath: ".mcp.json", sourceName: "market", transport: "stdio", command: ["market"], environment: {} } },
    ],
  }]
  installedPackages = [{
    packageId: "package:finance", installedGraphDigest: "sha256:" + "f".repeat(64), displayName: "金融投研", rootComponentName: "bundle--global--package:finance",
    version: "1.0.0", origin: "catalog", desiredState: "enabled",
    components: [
      { componentId: "package:finance", kind: "bundle", name: "bundle--global--package:finance", required: true, desiredState: "enabled" },
      { componentId: "s1", kind: "skill", name: "filing", required: true, desiredState: "enabled" },
      { componentId: "a1", kind: "agent", name: "analyst", required: true, desiredState: "enabled" },
      { componentId: "m1", kind: "mcp", name: "finance-market", required: true, desiredState: "enabled" },
    ],
  }]
  const ready = { auth: { kind: "not_required" }, connection: { kind: "connected", toolCount: 1 }, loaded: "loaded" }
  projections = [{ ...statusOf("package:finance", "enabled", { components: [
    { componentId: "s1", kind: "skill", enabled: true, displayName: "财报速读", shortDescription: "读最近四个季度的财报", ...ready },
    { componentId: "a1", kind: "agent", enabled: true, displayName: "投研分析师", shortDescription: "拆解研究问题", ...ready },
    { componentId: "m1", kind: "mcp", name: "finance-market", enabled: true, displayName: "实时行情与财报", ...ready },
  ] }), displayName: "金融投研" }]
  return root
}
async function selectTab(root: ParentNode, label: string) {
  const tab = qa('[role="tab"]', root).find((node) => node.textContent?.startsWith(label))!
  for (const type of ["pointerdown", "mousedown", "pointerup", "mouseup", "click"]) tab.dispatchEvent(new MouseEvent(type, { bubbles: true, button: 0 }))
  await waitFor(() => expect(tab.getAttribute("aria-selected")).toBe("true"))
}
const rules = (root: ParentNode) => qa("[data-entity-tools] .ui-rule", root).map((node) => node.textContent)

test("0.3.7 r2 技能 / 助手频道列包里的单个条目(来自 包名),不出现整包卡;技能详情:一排页签、指令说明不带文件头、工具与依赖用只读权限、附带文件", async () => {
  reset()
  await financeFixture()
  mount("skills")
  const card = () => q('[data-group="installed"] [data-entity-card="skill"][data-entity-name="filing"]')
  await waitFor(() => expect(card()).toBeInstanceOf(HTMLElement))
  expect(q("b", card()!)?.textContent).toBe("财报速读")
  expect(q(".ui-badge.src", card()!)?.textContent).toBe("来自 金融投研")
  expect(q(".codepuppy-ext-kit-desc", card()!)?.textContent).toBe("读最近四个季度的财报")
  // 整包卡只在「扩展包」频道;技能频道里也不出现这个包的助手或连接器。
  expect(html(q('[data-installed-package="package:finance"]'))).toBeNull()
  expect(qa('[data-entity-package="package:finance"]').map((node) => node.getAttribute("data-entity-name"))).toEqual(["filing"])
  // 动作位定宽(72):已安装卡是「⋯」,住在动作位里。
  expect(q(":scope > .codepuppy-ext-kit-act [data-more]", card()!)).toBeInstanceOf(HTMLElement)
  expect(await openMenu(q("[data-more]", card()!))).toEqual(["view", "state", "package"])
  click(q("[data-menu-item='view']"))

  await waitFor(() => expect(q('[data-entity-detail="skill"] [data-entity-body="skill"]')).toBeInstanceOf(HTMLElement))
  expect(calls.entityDetail).toEqual([{ source: "package", kind: "skill", packageId: "package:finance", scopeKey: "", name: "filing" }])
  const detail = q('[data-entity-detail="skill"]')!
  expect(q("h2", detail)?.textContent).toBe("财报速读")
  expect(q("[data-entity-provenance='package']", detail)?.textContent).toBe("来自 金融投研")
  expect(q("[data-entity-summary]", detail)?.textContent).toBe("读最近四个季度的财报")
  expect(q(".codepuppy-ext-crumb-link", detail)?.textContent).toBe("技能")
  // 与扩展包详情同一套:一排页签,附带文件有几个写几个。
  expect(qa('[role="tab"]', detail).map((tab) => tab.textContent)).toEqual(["指令说明", "工具与依赖2", "附带文件1"])
  const body = q("[data-entity-body='skill']", detail)!
  expect(q("h2", body)?.textContent).toBe("步骤")
  expect(body.textContent).toContain("{secret:API_TOKEN}")
  expect(body.textContent).not.toContain("name: filing")
  await selectTab(detail, "工具与依赖")
  await waitFor(() => expect(rules(detail)).toEqual(["每次询问", "允许"]))
  // 组头:内置工具一组、连接器按它的名字一组;权限列是只读的 128 宽规则,不是下拉。
  expect(qa("[data-entity-tools] .grp-h", detail).map((node) => node.textContent)).toEqual(["内置工具", "实时行情与财报"])
  expect(q("[data-entity-tools] [data-entity-tool='Bash(python3 *)']", detail)?.textContent).toContain(zh["codepuppy.settings.toolName.shell"])
  expect(html(q("[data-entity-tools] select, [data-entity-tools] .ui-select", detail))).toBeNull()
  await selectTab(detail, "附带文件")
  await waitFor(() => expect(q("[data-entity-files]", detail)?.textContent).toContain("scripts/parse.py"))
  expect(q("[data-entity-files]", detail)?.textContent).not.toContain("SKILL.md")
  // 返回回到技能频道。
  click(q("[data-entity-back]"))
  await waitFor(() => expect(card()).toBeInstanceOf(HTMLElement))
  expect(html(q("[data-entity-detail]"))).toBeNull()
})

test("0.3.7 r2 助手详情:角色设定取包里助手自己的指令(不为空)、模型与记忆写成人话、工具与权限分组只读、预载技能点进技能详情;来自扩展包的链接打开那个扩展包", async () => {
  reset()
  await financeFixture()
  mount("agents")
  const card = () => q('[data-group="installed"] [data-entity-card="agent"][data-entity-name="analyst"]')
  await waitFor(() => expect(card()).toBeInstanceOf(HTMLElement))
  expect(q("b", card()!)?.textContent).toBe("投研分析师")
  expect(q(".ui-badge.src", card()!)?.textContent).toBe("来自 金融投研")
  click(card())
  await waitFor(() => expect(q('[data-entity-detail="agent"] [data-entity-body="agent"]')).toBeInstanceOf(HTMLElement))
  const detail = q('[data-entity-detail="agent"]')!
  expect(q("h2", detail)?.textContent).toBe("投研分析师")
  expect(qa('[role="tab"]', detail).map((tab) => tab.textContent)).toEqual(["角色设定", "工具与权限3", "预载技能1"])
  expect(q("[data-entity-body='agent']", detail)?.textContent).toContain("你是投研分析师")
  expect(q("[data-entity-body='agent']", detail)?.textContent).not.toContain("description:")
  expect(q("[data-entity-model]", detail)?.textContent).toBe("模型：sonnet（推理：高）")
  expect(detail.textContent).toContain("记忆：项目级独立记忆")
  await selectTab(detail, "工具与权限")
  await waitFor(() => expect(rules(detail)).toEqual(["允许", "每次询问", "禁止"]))
  expect(qa("[data-entity-tools] .grp-h", detail).map((node) => node.textContent)).toEqual(["内置工具"])
  // 预载技能:一行一个技能,点进那个技能的详情。
  await selectTab(detail, "预载技能")
  await waitFor(() => expect(q("[data-entity-skill='filing']", detail)?.textContent).toContain("财报速读"))
  click(q("[data-entity-skill='filing'] .ui-dir-hit", detail))
  await waitFor(() => expect(q('[data-entity-detail="skill"] h2')?.textContent).toBe("财报速读"))
  // 来自扩展包:点包名打开它的扩展包详情。
  click(q("[data-entity-open-package]"))
  await waitFor(() => expect(q("[data-package-detail]")?.getAttribute("data-package-detail")).toBe("package:finance"))
  expect(html(q("[data-entity-detail]"))).toBeNull()
})

test("0.3.7 r2 扩展包详情「技能 / 助手」页签里点一行打开它的详情,返回回到这个扩展包", async () => {
  reset()
  await financeFixture()
  mount("packages")
  await managePackage("package:finance")
  await openDetailTab("助手")
  await waitFor(() => expect(q("[data-package-capability='analyst']")).toBeInstanceOf(HTMLElement))
  click(q("[data-package-capability='analyst'] [data-package-capability-open]"))
  await waitFor(() => expect(q('[data-entity-detail="agent"] h2')?.textContent).toBe("投研分析师"))
  // 返回链接写扩展包的名字,点它回到扩展包详情,不回频道。
  expect(q("[data-entity-back]")?.textContent).toBe("金融投研")
  click(q("[data-entity-back]"))
  await waitFor(() => expect(q("[data-package-detail]")?.getAttribute("data-package-detail")).toBe("package:finance"))
  expect(html(q("[data-entity-detail]"))).toBeNull()
  // 技能页签同样可点(整行)。
  await openDetailTab("技能")
  click(q("[data-package-capability='filing']"))
  await waitFor(() => expect(q('[data-entity-detail="skill"] h2')?.textContent).toBe("财报速读"))
  expect(q("[data-entity-back]")?.textContent).toBe("金融投研")
})

test("0.3.7 r2 左栏「已安装扩展包」每个已装的包 / 独立条目只列一次,不随当前分类变;包含不止一种条目的包也只占一行", async () => {
  reset()
  await financeFixture()
  receipts = [receipt("mcp:git", "git", "mcp"), receipt("skill:notes", "notes", "skill")]
  mount("connectors")
  const { ExtensionsSidebar } = await import("../src/renderer/features/extensions/index")
  const side = document.createElement("div")
  side.id = "sidebar-host"
  document.body.append(side)
  disposals.push(render(() => createComponent(ExtensionsSidebar, { projectDir: "/work/app", directory: "/work/app", onSearch: () => {} }), side))
  const names = () => qa('#sidebar-host section[aria-label="已安装扩展包"] .cs-item .cs-hit > .lbl').map((node) => node.textContent)
  await waitFor(() => expect(names()).toEqual(["git", "notes", "金融投研"]))
  expect(q("#sidebar-host [data-installed-count]")?.textContent).toBe("3")
  for (const section of ["skills", "agents", "packages", "connectors"] as const) {
    setHubSection(section)
    await flush()
    expect(names(), section).toEqual(["git", "notes", "金融投研"])
  }
})

test("0.3.7 r2 详情页的只读权限与扩展包详情可改的权限下拉同宽(128),右边线对齐", async () => {
  const fs = await import("node:fs")
  const path = await import("node:path")
  const css = (file: string) => fs.readFileSync(path.join(import.meta.dir, "../src/renderer", file), "utf8")
  expect(css("design-system/components.css")).toMatch(/\.ui-rule \{[^}]*width: 128px/)
  expect(css("extensions/extension-hub.css")).toMatch(/\.package-tool-permission \.ui-select \{[^}]*width: 128px/)
  expect(css("extensions/extension-hub.css")).toMatch(/\.codepuppy-ext-kit-act \{[^}]*min-width: 72px/)
})

test("0.3.7 r2 预载技能在别的包里或是本机文件:点那一行打开它自己的技能详情;哪儿都找不到的不给打开", async () => {
  reset()
  await financeFixture()
  // 助手预载三个技能:本包的 filing、另一个已装包里的 drafting、本机文件里的 review-pr,外加一个哪儿都没有的 ghost。
  const analyst = (entityRows[0] as { entries: { entry: { invocation: { preloadSkills: string[] } } }[] }).entries[1]!.entry
  analyst.invocation.preloadSkills = ["filing", "drafting", "review-pr", "ghost"]
  installedPackages = [...installedPackages, {
    packageId: "package:writing", installedGraphDigest: "sha256:" + "e".repeat(64), displayName: "写作", rootComponentName: "bundle--global--package:writing",
    version: "1.0.0", origin: "catalog", desiredState: "enabled",
    components: [
      { componentId: "package:writing", kind: "bundle", name: "bundle--global--package:writing", required: true, desiredState: "enabled" },
      { componentId: "w1", kind: "skill", name: "drafting", required: true, desiredState: "enabled" },
    ],
  }]
  const skill = `${nativeHome}/.claude/skills/review-pr/SKILL.md`
  await nativeFixture()
  await nativeMain!.sync("/work/any", [{ file: skill, kind: "skill", entry: "review-pr", active: true }])
  mount("agents")
  const card = () => q('[data-group="installed"] [data-entity-card="agent"][data-entity-name="analyst"]')
  await waitFor(() => expect(card()).toBeInstanceOf(HTMLElement))
  const openAgent = async () => {
    click(card())
    await waitFor(() => expect(q('[data-entity-detail="agent"] [data-entity-body="agent"]')).toBeInstanceOf(HTMLElement))
    await selectTab(q('[data-entity-detail="agent"]')!, "预载技能")
    await waitFor(() => expect(q("[data-entity-skill='drafting']")).toBeInstanceOf(HTMLElement))
  }
  await openAgent()
  // 能打开的三行带打开动作;ghost 不可点。
  expect(qa("[data-entity-skill][data-entity-skill-open]").map((node) => node.getAttribute("data-entity-skill"))).toEqual(["filing", "drafting", "review-pr"])
  expect(q("[data-entity-skill='ghost'] .ui-dir-hit")).toBeNull()
  // 别的包里的技能:引用指向那个包(不是助手自己的包)。
  click(q("[data-entity-skill='drafting'] .ui-dir-hit"))
  await waitFor(() => expect(calls.entityDetail.at(-1)).toEqual({ source: "package", kind: "skill", packageId: "package:writing", scopeKey: "", name: "drafting" }))
  click(q("[data-entity-back]"))
  await waitFor(() => expect(card()).toBeInstanceOf(HTMLElement))
  // 本机文件里的技能:引用指向那份文件。
  await openAgent()
  click(q("[data-entity-skill='review-pr'] .ui-dir-hit"))
  await waitFor(() => expect(calls.entityDetail.at(-1)).toEqual({ source: "native", kind: "skill", file: skill, entry: "review-pr" }))
})

test("0.3.7 r2 含不止一个技能的目录包是整个扩展包:技能频道的推荐与页内搜索都不出整包卡,只在「扩展包」频道出现", async () => {
  reset()
  const manifests = catalogFixture().usable.map((item) => item.manifest)
  const views = await Promise.all(["skill:conventional-commits", "bundle:design"].map((id) => evaluatePackageForHost(manifests.find((manifest) => manifest.id === id)!)))
  const design = manifests.find((manifest) => manifest.id === "bundle:design")!
  const previousCatalog = remoteCatalog
  remoteCatalog = { source: "remote", catalog: { version: "hub-multi-skill", entries: [], packages: views } }
  const previousSearch = window.api.ext.sourcesSearch
  Object.assign(window.api.ext, { sourcesSearch: async (query: string) => ({ searchId: "page-search", query, sources: [], candidates: [] }) })
  const cards = () => qa("[data-package-card]").map((card) => card.getAttribute("data-package-card"))
  try {
    mount("skills")
    await waitFor(() => expect(cards()).toEqual(["skill:conventional-commits"]))
    expect(q('[data-package-card="bundle:design"]')).toBeNull()
    const input = q<HTMLInputElement>('input[type="search"]')!
    input.value = design.presentation!.displayName!
    input.dispatchEvent(new Event("input", { bubbles: true }))
    // 进入搜索态(列表换成搜索结果);本页搜索结果里没有这张整包卡 —— 它不是单个技能。
    await waitFor(() => expect(q('[data-group-id="recommended"]')).toBeNull())
    await flush()
    expect(q("[data-page-search-results] [data-package-card='bundle:design']")).toBeNull()
    input.value = ""
    input.dispatchEvent(new Event("input", { bubbles: true }))
    click(q('[data-tab="packages"]'))
    await waitFor(() => expect(cards()).toEqual(["skill:conventional-commits", "bundle:design"]))
  } finally {
    remoteCatalog = previousCatalog
    Object.assign(window.api.ext, { sourcesSearch: previousSearch })
  }
})

// C2 / AC-12:详情页「测试连接」—— 状态没读到时说「检查中」;点了之后说正在测试;结束后说这一次的结果(main 从同一次收敛取的):
// 通过、失败(登记过的原因说人话,没登记的原文照给)、没有结果就是未确认。
test("C2 AC-12 the detail's 测试连接 shows checking before the state is read, then this test's own result", async () => {
  reset()
  const entry = await realInstalledPackage(0)
  const componentId = entry.entries[0]!.id
  const connected = () => {
    const readiness = { auth: { kind: "authenticated" }, connection: { kind: "connected", toolCount: 4 }, loaded: "loaded" }
    return { ...statusOf(entry.id, "enabled", { actions: ["reconnect", "reauthorize", "details"], components: [mcpComponent("github", readiness)] }), readiness, displayName: "GitHub" }
  }
  projections = []
  mount()
  await managePackage(entry.id)
  const row = () => q(`[data-connector="${componentId}"]`)
  await waitFor(() => expect(row()?.textContent).toContain("检查中"))
  expect(row()?.textContent).not.toContain("未连接")
  // The header word says the same: one 检查中 in the row, one in the header, no 部分就绪 0 / N.
  expect(leavesSaying("检查中", q("[data-package-detail]")!).length).toBeGreaterThanOrEqual(2)
  expect(q("[data-package-detail]")?.textContent).not.toContain("部分就绪")
  // main's real shape when this round could not read the engine and the connector has no known state yet: the projection exists
  // (observation unavailable, loaded unknown). Still 检查中 in the row and the header, never 正在连接 or 部分就绪 0 / 1.
  const unread = { auth: { kind: "not_required" }, connection: { kind: "connecting" }, loaded: "unknown" }
  projections = [{ ...statusOf(entry.id, "connecting", { actions: ["details"], components: [{ ...mcpComponent("github", unread), shortDescription: "unread round" }] }), readiness: unread, observation: "unavailable", displayName: "GitHub" }]
  refreshHub()
  await waitFor(() => expect(row()?.textContent).toContain("unread round"))
  expect(q('[data-package-detail] .ui-status.pill')?.getAttribute("data-status")).toBe("running")
  expect(row()?.textContent).toContain("检查中")
  expect(row()?.textContent).not.toContain("正在连接")
  expect(q('[data-package-detail] .ui-status.pill')?.textContent).toBe("检查中")
  expect(q("[data-package-detail]")?.textContent).not.toContain("部分就绪")
  // The engine itself reporting the connector as starting is an observation: that one says 正在连接.
  projections = [{ ...statusOf(entry.id, "connecting", { actions: ["details"], components: [{ ...mcpComponent("github", unread), shortDescription: "engine says starting" }] }), readiness: unread, displayName: "GitHub" }]
  refreshHub()
  await waitFor(() => expect(row()?.textContent).toContain("正在连接"))
  expect(q('[data-package-detail] .ui-status.pill')?.textContent).toBe("部分就绪 0 / 1 个连接器可用")
  projections = [connected()]
  refreshHub()
  await waitFor(() => expect(row()?.textContent).toContain("已连接"))
  const test = () => q<HTMLButtonElement>("[data-detail-test-connection]", row()!)
  const attempt = () => q("[data-connector-attempt]", row()!)
  const runTest = async (attempts: unknown[] | undefined) => {
    let settle!: () => void
    reconnectPending = new Promise((resolve) => (settle = resolve))
    reconnectAttempts = attempts
    click(test())
    await waitFor(() => expect(attempt()?.getAttribute("data-connector-attempt")).toBe("testing"))
    expect(attempt()?.textContent).toBe("正在测试连接…")
    settle()
    await waitFor(() => expect(attempt()?.getAttribute("data-connector-attempt")).not.toBe("testing"))
    return attempt()!
  }
  const failed = await runTest([{ componentId, outcome: "failed", reason: "[codepuppy:handshake_timeout] the server did not answer" }])
  expect(failed.getAttribute("data-connector-attempt")).toBe("failed")
  expect(failed.textContent).toStartWith("本次测试失败：")
  expect(failed.textContent).not.toContain("[codepuppy:")
  const plain = await runTest([{ componentId, outcome: "failed", reason: "Installed connector definition is invalid" }])
  expect(plain.textContent).toBe("本次测试失败Installed connector definition is invalid")
  const passed = await runTest([{ componentId, outcome: "connected" }])
  expect(passed.textContent).toBe("本次测试通过")
  const none = await runTest(undefined)
  expect(none.getAttribute("data-connector-attempt")).toBe("unconfirmed")
  expect(none.textContent).toBe("未取得本次测试结果，连接未确认")
  expect(reconnects).toEqual(Array(4).fill({ packageId: entry.id, scopeKey: "", componentId }))
})

// AC-12:扩展包清单还没读完 —— 页面说「读取中」、左栏不显示 0,也不说「还没有安装」;读完了照常列出。
test("AC-12 an installed-package list still being read shows reading, never zero or empty", async () => {
  reset()
  const entry = await realInstalledPackage(0)
  let release!: () => void
  installedPackagesPending = new Promise((resolve) => (release = resolve))
  const { ExtensionsSidebar } = await import("../src/renderer/features/extensions/index")
  const side = document.createElement("div")
  side.id = "sidebar-host"
  document.body.append(side)
  disposals.push(render(() => createComponent(ExtensionsSidebar, { projectDir: "/work/app", directory: "/work/app", onSearch: () => {} }), side))
  mount("packages")
  await waitFor(() => expect(q("[data-packages-loading]")).toBeInstanceOf(HTMLElement))
  expect(q("[data-packages-loading]")?.getAttribute("aria-busy")).toBe("true")
  expect(q('[data-group-id="installed"]')?.textContent).toContain("读取中")
  expect(document.body.textContent).not.toContain(zh["codepuppy.ext.empty"])
  expect(q("#sidebar-host [data-installed-count]")?.textContent).toBe("…")
  // The sidebar list itself: reading, never 还没有安装扩展包 before the first read.
  expect(q("#sidebar-host [data-installed-loading]")?.textContent).toBe("读取中…")
  expect(q("#sidebar-host [data-installed-loading]")?.getAttribute("aria-busy")).toBe("true")
  expect(q("#sidebar-host")?.textContent).not.toContain("还没有安装扩展包")
  release()
  await waitFor(() => expect(q(`[data-installed-package="${entry.id}"]`)).toBeInstanceOf(HTMLElement))
  expect(q("[data-packages-loading]")).toBeNull()
  await waitFor(() => expect(q("#sidebar-host [data-installed-count]")?.textContent).toBe("1"))
  expect(q("#sidebar-host [data-installed-loading]")).toBeNull()
  expect(q('#sidebar-host section[aria-label="已安装扩展包"] .cs-item')).toBeInstanceOf(HTMLElement)
  expect(q("#sidebar-host")?.textContent).not.toContain("还没有安装扩展包")
})

// AC-12:什么都没装 —— 第一次读完之前左栏说「读取中…」,读完才说「还没有安装扩展包」并给出 0;读不到是第三种样子。
test("AC-12 an empty installed list says reading until the first read, then empty with 0", async () => {
  reset()
  let release!: () => void
  installedPackagesPending = new Promise((resolve) => (release = resolve))
  const { ExtensionsSidebar } = await import("../src/renderer/features/extensions/index")
  const side = document.createElement("div")
  side.id = "sidebar-host"
  document.body.append(side)
  disposals.push(render(() => createComponent(ExtensionsSidebar, { projectDir: "/work/app", directory: "/work/app", onSearch: () => {} }), side))
  await waitFor(() => expect(q("#sidebar-host [data-installed-loading]")?.textContent).toBe("读取中…"))
  expect(q("#sidebar-host [data-installed-count]")?.textContent).toBe("…")
  expect(q("#sidebar-host")?.textContent).not.toContain("还没有安装扩展包")
  expect(q("#sidebar-host")?.textContent).not.toContain("读不到已安装列表")
  release()
  await waitFor(() => expect(q("#sidebar-host")?.textContent).toContain("还没有安装扩展包"))
  expect(q("#sidebar-host [data-installed-count]")?.textContent).toBe("0")
  expect(q("#sidebar-host [data-installed-loading]")).toBeNull()
})

// C2 / AC-12:同名助手(自己建的 build 与应用自带的 build)在搜索结果里各带来源,菜单按钮的名字也分得开;助手菜单按 Esc 只收起菜单、
// 焦点回到按钮、页面不退一层;接着按原词重试来源,只重跑查询,不碰助手配置。
test("C2 AC-12 same-named agents carry their source; Esc closes the agent menu back to its button; a source retry then leaves agent settings alone", async () => {
  reset()
  const { PLUGIN_SOURCE_ORDER } = await import("../../ext/host/shared/plugin-install")
  const queries: string[] = []
  const previous = window.api.ext.sourcesSearch
  Object.assign(window.api.ext, { sourcesSearch: async (query: string) => {
    queries.push(query)
    const sources = PLUGIN_SOURCE_ORDER.map((source) => queries.length === 1 && source === "mcp-registry" ? { source, status: "failed" as const, reason: "format" as const, detail: "Registry namespace is invalid" } : { source, status: "ok" as const, matched: 0, skipped: 0 })
    return { searchId: "search_c2", query, sources, candidates: [] }
  } })
  try {
    mount("agents")
    const input = q<HTMLInputElement>('input[type="search"]')!
    input.value = "build"
    input.dispatchEvent(new Event("input", { bubbles: true }))
    await waitFor(() => expect(q("[data-own-agent='build']")).toBeInstanceOf(HTMLElement))
    await waitFor(() => expect(q("[data-builtin-agent='build']")).toBeInstanceOf(HTMLElement))
    expect(q("[data-own-agent='build'] .ui-badge.src")?.textContent).toBe("本机全局")
    expect(q("[data-builtin-agent='build'] .ui-badge.src")?.textContent).toBe("系统内置")
    const own = q<HTMLButtonElement>("[data-own-agent='build'] [data-more]")!
    const builtin = q<HTMLButtonElement>("[data-builtin-agent='build'] [data-more]")!
    expect(own.getAttribute("aria-label")).toBe("本机全局 build 更多")
    expect(builtin.getAttribute("aria-label")).toBe("系统内置 build 更多")
    await Bun.sleep(300) // The production source query is debounced by 250 ms.
    await waitFor(() => expect(q('[data-source-failure="mcp-registry"]')).toBeInstanceOf(HTMLElement))

    builtin.focus()
    await openMenu(builtin)
    expect(builtin.getAttribute("aria-expanded")).toBe("true")
    document.activeElement!.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }))
    await waitFor(() => expect(q("[data-menu]")).toBeNull())
    expect(document.activeElement).toBe(builtin)
    expect(builtin.getAttribute("aria-expanded")).toBe("false")
    expect(q<HTMLInputElement>('input[type="search"]')?.value).toBe("build")

    click(q('[data-source-failure="mcp-registry"] [data-source-retry]'))
    await waitFor(() => expect(queries).toEqual(["build", "build"]))
    await waitFor(() => expect(q("[data-source-failure]")).toBeNull())
    expect(calls.builtinApply).toEqual([])
    expect(q("[data-builtin-agent='build']")).toBeInstanceOf(HTMLElement)
  } finally { Object.assign(window.api.ext, { sourcesSearch: previous }) }
})
