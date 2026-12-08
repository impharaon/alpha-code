import { ReadableStream, WritableStream, TransformStream } from "node:stream/web"
// 独立进程运行：真实 Solid DOM 构建 + 生产 ExtensionHub/ExtensionDetail。
// 随包 catalog 当前没有 packages[]；下列五态均由 pin 的 producer corpus 显式构造，
// 只证明生产 renderer 路径可达，不声称线上已经有 package 流量。


import { layoutPaths } from "../src/main/user-data-layout"

import { afterAll, afterEach, describe, expect, mock, spyOn, test } from "bun:test"
import { transformAsync } from "@babel/core"
import presetTypescript from "@babel/preset-typescript"
import { GlobalRegistrator } from "@happy-dom/global-registrator"
import presetSolid from "babel-preset-solid"
import { createHash } from "node:crypto"
import { existsSync, mkdtempSync, readFileSync, readdirSync, rmSync, statSync } from "node:fs"
import { tmpdir } from "node:os"
import { join, resolve } from "node:path"
import { rendererCatalogFixture } from "../test-fixtures/catalog-v2/fixture"
const bundledCatalog = await rendererCatalogFixture()
import d5OldCatalog from "../src/renderer/extensions/testvectors/d5-old-catalog.json"
import type { CatalogPackageViewV1 } from "../src/shared/catalog-package-view"
import type { PluginPackageV2 } from "@codepuppy/kernel"
import { catalogFixture, catalogWithPackages, packageArchive } from "../test-fixtures/catalog-v2/fixture"
import { evaluatePackageForHost, resolveVerifiedPackageV1 } from "../src/main/package-installability"
import { createPackageAdmissionCoordinator, installDesktopPackageV1, savePackageSecretsV1, readPackageAuthorizationV1, splitPackageCredentialValues } from "../src/main/package-admission"
import { installCatalog, setPackageStateV1 } from "../src/main/ext-install-planner"
import { createPluginSources, type SourceSearchResultV1 } from "../src/main/plugin-sources"
import { fixtureFetch } from "../test-fixtures/plugin-helper/source-fetch"
import { packageStoreFixture } from "./package-store-fixture"
import { readPackageLedgerStateV1, installedPackages } from "../src/main/packages-store/queries"
import * as ledgerQueries from "../src/main/packages-store/queries"
const readPackageGraphs = (root: string) => { const state = readPackageLedgerStateV1(root); return state.ok ? { ok: true, packageGraphs: state.packageGraphs } : state }
let currentLedger: ReturnType<typeof packageStoreFixture> | undefined
const fixtureDirectories: string[] = []
import { uninstallPackageV1 } from "../src/main/ext-package-uninstall"
import { evaluateRemoteCatalogPackages, PACKAGE_DETAIL_IPC_CHANNEL, registerPackageCatalogReadIpcHandlers, type RemoteCatalogResult } from "../src/main/remote-catalog"
import { dict as zh } from "../src/renderer/i18n/zh"
import { LEAF_COMMAND_ID, LEAF_MCP_ID, LEAF_SKILL_ID, MIXED_BUNDLE_PACKAGE_ID, mixedBundleFixture, ROOT_AGENT_ID } from "./package-mixed-bundle.fixture"

const consoleOutput: unknown[] = []
const originalConsole = { log: console.log, warn: console.warn, error: console.error }
for (const method of ["log", "warn", "error"] as const) console[method] = (...args: unknown[]) => { consoleOutput.push(args) }
afterAll(() => Object.assign(console, originalConsole))

GlobalRegistrator.register()
// The same process runs main ZIP verification: retain Node streams across the DOM boundary.
Object.assign(globalThis, { ReadableStream, WritableStream, TransformStream })
const solid = await import("solid-js/dist/solid.js")
mock.module("solid-js", () => solid)
const solidWeb = await import("solid-js/web/dist/web.js")
mock.module("solid-js/web", () => solidWeb)

Bun.plugin({
  name: "ext-package-detail-solid-components",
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

/** `#784` G20:详情页的「移除此扩展包」**必须经过数据层**(`ext.uninstallPackage`),
 *  因为引擎重载接在那一层。它若绕回 `extIpc.uninstallPackage` 直连,包照样被删掉、
 *  下面所有既有断言照样绿 —— 只有这个计数器会停在 0。 */
const dataLayerPackageUninstalls: string[] = []
const extensions = {
  store: {
    mcp: {},
    receipts: [],
    projectReceipts: [],
    agents: [],
    sessionGrants: [],
    sessionLink: {},
    // `#1529`:三档状态行(生产 store 恒有这一键;替身缺它,详情页读不到就当没有)。
    hubRows: [], hubWarnings: [],
    ready: true,
    error: false,
  },
  factorySkills: () => [],
  isInstalled: () => false,
  refresh: async () => {},
  refreshEngine: async () => true,
  requestEngineReload: async () => true,
  listInstalledPackages: async () => extIpcRef!.installedPackages(),
  installPackage: async (packageId: string) => extIpcRef!.installPackage(packageId),
  setPackageState: async (intent: { packageId: string; state: "enabled" | "disabled" }) => extIpcRef!.setPackageState(intent),
  uninstallPackage: async (packageId: string) => {
    dataLayerPackageUninstalls.push(packageId)
    // **照生产那条链走**:`use-extensions.uninstallPackage` 调的是 `extIpc`(`#765` 的呈现咽喉),
    // 不是 `window.api.ext`。这里若图省事直连桥,「整包卸载的 warning 到得了用户面」那条闸
    // 会因为**替身**绕过咽喉而变红 —— 那是夹具在替被测代码改文法,不是缺陷。
    return extIpcRef!.uninstallPackage(packageId)
  },
  /** `#810`:安装意图收口到数据层之后,本文件的三条 package 路径也从这里出站。
   *  同样**照生产那条链走**(`extIpc` 而不是 `window.api.ext`),理由与上面那条逐字相同;
   *  `scope` 由数据层钉死 global —— 生产实现就是这么做的,替身不许自己另发明一个。
   *  「装完必须让引擎重扫」的判据不在本文件(这里的 `refreshEngine` 是常量桩),
   *  它在 `src/renderer/engine-cases.test.ts`。 */
  installCatalogIntent: async (intent: { catalogId: string }) =>
    extIpcRef!.installCatalog({ ...intent, scope: { scope: "global" } }),
}
/** `extIpc` 会牵出 `Toast` → solid,只能在 registrator 之后动态 import;上面的替身按调用时求值。 */
let extIpcRef: typeof import("../src/renderer/extensions/ext-ipc").extIpc | undefined

const realUseExtensionsModule = await import("../src/renderer/extensions/use-extensions")
mock.module("../src/renderer/extensions/use-extensions", () => ({
  ...realUseExtensionsModule,
  useExtensions: () => extensions,
  isAuthzRequired: () => false,
  isLocalPluginRoute: () => false,
}))
mock.module("../src/renderer/auth-recovery", () => ({
  subscribeAuthState: (listener: (state: { status: "logged-out"; mode: "byok" }) => void) => {
    listener({ status: "logged-out", mode: "byok" })
    return () => {}
  },
}))
mock.module("@solidjs/router", () => ({
  useLocation: () => ({ pathname: "/" }),
}))
mock.module("../src/renderer/codepuppy-ui/Banner", () => ({
  Banner: () => null,
}))

const { createComponent } = solid
const { render } = solidWeb
const { ExtensionHub } = await import("../src/renderer/extensions/extension-hub")
// 必须**动态** import:静态 import 会在 registrator 之前牵出 solid-js,整个文件拿到 server 构建
// (指纹 = 报错与改动无关且全文件一起挂)。这条纪律写在 CLAUDE.md 的《本机验证陷阱》里。
const { ToastViewport, pushToast } = await import("../src/renderer/codepuppy-ui/Toast")
extIpcRef = (await import("../src/renderer/extensions/ext-ipc")).extIpc as unknown as typeof extIpcRef
const { setHubSection } = await import("../src/renderer/extensions/ext-hub-state")

const disposals: Array<() => void> = []
const secretCanary = "REQ128_RENDERER_SECRET_CANARY_64f91d"
const CLOUD_PACKAGE_ID = "package:cloud-image"
const cloudManifest = () => catalogFixture().usable.find(item => item.manifest.id === CLOUD_PACKAGE_ID)!.manifest

const packageFixture = async (options?: { withCloud?: boolean }) => {
  const original = catalogFixture().usable.find(item => item.manifest.id === "package:github")!
  const make = (id: string, secret: boolean) => {
    const manifest = structuredClone(original.manifest)
    manifest.id = id
    manifest.name = id.slice(8)
    manifest.presentation = { ...manifest.presentation, displayName: "Generic Remote MCP · 本地化" }
    manifest.description = "Generic Phase 1 compiler corpus input."
    const entry = manifest.entries[0]!
    if (entry.kind !== "mcp" || entry.transport === "stdio") throw Error("Remote fixture changed")
    entry.id = "mcp:" + manifest.name
    entry.sourceName = manifest.name
    entry.headers = secret ? { Authorization: ["Bearer ", { secret: "A_KEY" }] } : {}
    manifest.secrets = secret ? [{ id: "A_KEY", componentId: entry.id, label: "A_KEY", targets: [] }] : []
    return { ...original, manifest }
  }
  const ready = make("package:renderer-ready", false)
  const prerequisite = make("package:renderer-prerequisite", true)
  const bundle = await mixedBundleFixture()
  const cloud = options?.withCloud ? catalogFixture().usable.find(item => item.manifest.id === CLOUD_PACKAGE_ID)! : undefined
  const catalog = { ...catalogFixture(), usable: [ready, prerequisite, ...bundle.catalog.usable, ...(cloud ? [cloud] : [])], needsNewerApp: ["package:renderer-update"] }
  const raw = { source: "remote" as const, catalog, version: catalog.version, fetchedAt: catalog.generatedAt, via: "channel-stable" as const, channel: "stable" as const }
  let readyInstalled = false
  const complete = (id: string) => { if (id === ready.manifest.id) readyInstalled = true }
  const evaluator = async (manifest: PluginPackageV2) => {
    const view = await evaluatePackageForHost(manifest)
    return readyInstalled && manifest.id === ready.manifest.id ? { ...view, action: { kind: "none" as const, enabled: false, reasonCode: "package-compatible" as const }, presentation: { ...view.presentation, version: view.presentation.version + "-installed" } } : view
  }
  return { raw, evaluator, complete, fetchAsset: async (ref: { sha256: string }) => ref.sha256 === bundle.catalog.usable[0]!.payloadSha256!.slice(7) ? bundle.archive : packageArchive(ref.sha256 === cloud?.payloadSha256?.slice(7) ? CLOUD_PACKAGE_ID : "package:github") }
}

type Handler = (event: unknown, ...args: unknown[]) => unknown
let injectInstallWarning: string | null = null
let injectUninstallWarning: string | null = null

async function mountHarness(options?: {
  /** `#698` R3:给真实 admission 成功响应挂一条具名 warning,验证它到达用户面。 */
  injectInstallWarning?: string
  /** `#765`:同样的把戏挂在**另一条** IPC 上(整包卸载)。这条路径在生产代码里
   *  **没有任何一行 warning 呈现** —— 它绿,只可能是因为咽喉在 IPC 包装层干了活。 */
  injectUninstallWarning?: string
  preauthorized?: boolean
  failConfirmationOnce?: boolean
  failPreviewOnce?: boolean
  rejectPreviewOnce?: boolean
  /** REQ-235:追加一个 root 档案为 cloud@1 的签名包(其余夹具与断言不变)。 */
  withCloud?: boolean
}) {
  dataLayerPackageUninstalls.length = 0
  const fixture = await packageFixture({ withCloud: options?.withCloud })
  const tmp = mkdtempSync(join(tmpdir(), "package-renderer-wiring-"))
  await currentLedger?.close()
  const userData = join(tmp, "user-data")
  currentLedger = packageStoreFixture(userData)
  fixtureDirectories.push(tmp)
  const globalRoot = currentLedger.paths.engine
  const previousRoot = process.env.CODEPUPPY_GLOBAL_DIR
  // The install path's dependencies (admission plus the planner's gate and resolver).
  const admissionDeps = {
    loadVerifiedCatalog: async () => ({
      source: "remote" as const,
      catalog: fixture.raw.catalog,
      snapshotDigest: "a".repeat(64),
    }),
    root: () => globalRoot,
    userDataPath: userData,
    // `#828`:skill 载荷经验证共享 CAS 落 generation。测试里 CAS 与 userData 同根即可。


    fetchAsset: fixture.fetchAsset,

    now: () => new Date("2026-07-31T12:00:00.000Z"),
    resolveEntry: async () => null,
    resolvePackage: async (id: string, version: string) => resolveVerifiedPackageV1(fixture.raw.catalog, id, version),
    advisoryGate: () => ({ allowed: true as const }),

  }
  const admitPackage = createPackageAdmissionCoordinator(admissionDeps)
  const handlers = new Map<string, Handler>()
  const refresh = () =>
    evaluateRemoteCatalogPackages(fixture.raw, {
      packageEvaluator: fixture.evaluator,
    })
  registerPackageCatalogReadIpcHandlers(
    (channel, handler) => handlers.set(channel, handler),
    refresh,
  )

  const searchResults: SourceSearchResultV1[] = []
  const sourceProgress = new Set<(id: string, result: SourceSearchResultV1) => void>()
  const sources = createPluginSources({
    catalog: async () => {
      const result = await refresh()
      return result.source === "none" ? [] : (result.packageViews ?? [])
        .filter(view => view.verdict === "compatible")
        .map(view => ({ id: view.catalogId, source: "catalog" as const, name: view.presentation.displayName, displayName: view.presentation.displayName, description: view.presentation.description, kind: "plugin" as const, upstream: { version: view.presentation.version } }))
    },
    fetch: fixtureFetch,
  })

  injectInstallWarning = options?.injectInstallWarning ?? null
  injectUninstallWarning = options?.injectUninstallWarning ?? null
  const browseResults: unknown[] = []
  const detailResults: unknown[] = []
  const installIntents: unknown[] = []
  const installResults: unknown[] = []
  let failConfirmation = options?.failConfirmationOnce ?? false
  let failPreview = options?.failPreviewOnce ?? false
  let rejectPreview = options?.rejectPreviewOnce ?? false
  let updateChecks = 0
  Object.defineProperty(window, "api", {
    configurable: true,
    value: {
      updater: {
        check: async () => {
          updateChecks++
        },
      },
      auth: {
        start: async () => {},
      },
      // #2000 UX-03:管理页的密钥 / 设置对话框只经 main 的 `extensions.saveCredentials` 写 —— 这里是生产处理器
      // (ext-ipc「extensions-save-credentials」)的那两步:按授权清单分开(splitPackageCredentialValues),再写进包
      // (savePackageSecretsV1)。投影面本宿主没有:读状态如实失败,定制中心照旧走它自己的读面。
      extensions: {
        status: async () => { throw new Error("no projection surface in this harness") },
        onStatusChanged: () => () => {},
        cancelPrerequisite: async () => ({ ok: false as const, code: "not_found" as const }),
        saveCredentials: async (input: { packageId: string; values: Record<string, string> }) => {
          const authorization = await readPackageAuthorizationV1(input.packageId, admissionDeps)
          const split = splitPackageCredentialValues(input.values, authorization.ok ? authorization.items : [])
          if (!split) return { ok: false as const, code: "invalid_input" as const }
          const saved = await savePackageSecretsV1({
            packageId: input.packageId,
            ...(Object.keys(split.secrets).length ? { secrets: split.secrets } : {}),
            ...(Object.keys(split.options).length ? { options: split.options } : {}),
            ...(Object.keys(split.mcpVersions).length ? { mcpVersions: split.mcpVersions } : {}),
          }, admissionDeps)
          return saved.ok ? { ok: true as const, status: { components: [] } } : { ok: false as const, code: "io" as const, message: saved.reason }
        },
      },
      ext: {
      hostCode: { view: async () => ({ ok: true as const, value: [] }) },
        sourcesSearch: async (query: string, requestId: string) => {
          const result = await sources.searchSources(query, partial => {
            for (const listener of sourceProgress) listener(requestId, partial)
          })
          searchResults.push(result)
          return result
        },
        onSourcesSearchProgress: (listener: (id: string, result: SourceSearchResultV1) => void) => {
          sourceProgress.add(listener)
          return () => sourceProgress.delete(listener)
        },
        remoteCatalog: async () => {
          const result = await handlers.get("ext-remote-catalog")!(undefined)
          browseResults.push(result)
          return result
        },
        packageDetail: async (catalogId: string) => {
          const result = await handlers.get(PACKAGE_DETAIL_IPC_CHANNEL)!(undefined, catalogId)
          detailResults.push(result)
          return result
        },
        installedPackages: async () => {
          const state = readPackageLedgerStateV1(globalRoot)
          if (!state.ok) return { ok: false, reason: state.reason }
          return { ok: true, packages: state.packageGraphs.map((graph) => {
            const nodes = [graph.root, ...graph.children]
            const record = (kind: string, name: string) => state.records.find((entry) => entry.kind === kind && entry.name === name)!
            return { packageId: graph.packageId, installedGraphDigest: graph.installedGraphDigest, displayName: graph.displayName ?? null, rootComponentName: graph.root.name, origin: record(graph.root.kind, graph.root.name).origin, version: record(graph.root.kind, graph.root.name).version ?? null, desiredState: record(graph.root.kind, graph.root.name).desiredState, components: nodes.map((node) => ({ componentId: node.componentId, kind: node.kind, name: node.name, required: node.required, desiredState: record(node.kind, node.name).desiredState })) }
          }) }
        },
        packageAuthorization: (packageId: string) => readPackageAuthorizationV1(packageId, admissionDeps),
        // §4.5 / R8:已安装的能力视图只读包账本(生产 `ext-installed-capabilities` 调的同一个函数)。
        installedCapabilities: async (packageId: string, scope: "global" | { project: string }) => ledgerQueries.installedPackageCapabilities(packageId, scope),
        savePackageSecrets: (intent: unknown) => savePackageSecretsV1(intent, admissionDeps),
        setPackageState: (intent: unknown) => setPackageStateV1(intent, { ...admissionDeps }),
        installPackage: async (packageId: string) => {
          installIntents.push({ catalogId: packageId })
          if (rejectPreview) { rejectPreview = false; throw new Error("package renderer transport failed") }
          if (failPreview) { failPreview = false; const result = { ok: false, reason: "package renderer install unavailable" }; installResults.push(result); return result }
          const result = await installDesktopPackageV1(packageId, admissionDeps)
          const withWarning = injectInstallWarning && result.ok ? { ...result, warning: injectInstallWarning } : result
          installResults.push(withWarning)
          if (result.ok) fixture.complete(packageId)
          return withWarning
        },
        installCatalog: async (intent: unknown) => {
          installIntents.push(intent)
          if (
            rejectPreview &&
            typeof intent === "object" &&
            intent !== null &&
            !("authorization" in intent)
          ) {
            rejectPreview = false
            throw new Error("package renderer transport failed")
          }
          if (
            failPreview &&
            typeof intent === "object" &&
            intent !== null &&
            !("authorization" in intent)
          ) {
            failPreview = false
            const result = { ok: false as const, reason: "package renderer preview unavailable" }
            installResults.push(result)
            return result
          }
          const result = await installCatalog(intent, { ...admissionDeps, globalRoot: () => globalRoot })
          // `#698` R3:把一条具名 warning 挂在**真实** admission 成功响应上,验证它一路到达用户面。
          // 后端此刻已经诚实(离场组件停用了、残留没删掉会带 warning),但 hub 曾把它整个丢掉 ——
          // 「诚实只诚实到 IPC 边界」对用户不成立。
          const withWarning =
            injectInstallWarning && typeof result === "object" && result !== null && "ok" in result && result.ok === true
              ? { ...result, warning: injectInstallWarning }
              : result
          installResults.push(withWarning)
          if (
            typeof result === "object" &&
            result !== null &&
            "ok" in result &&
            result.ok === true &&
            typeof intent === "object" &&
            intent !== null &&
            "catalogId" in intent &&
            typeof intent.catalogId === "string"
          )
            fixture.complete(intent.catalogId)
          return withWarning
        },
        // `#698`:详情页的「移除此扩展包」由这两条读/写决定是否出现、按下去做什么。两条都接
        // **生产实现**(不是常量桩):否则「装完之后按钮会出现」就成了一句没人验证的话。
        packageInstalled: async (catalogId: string) => {
          const state = readPackageLedgerStateV1(globalRoot)
          if (!state.ok) return { ok: false as const, reason: state.reason }
          const graph = state.packageGraphs.find((candidate) => candidate.packageId === catalogId)
          if (!graph) return { installed: false as const }
          return {
            installed: true as const,
            packageId: graph.packageId,
            installedGraphDigest: graph.installedGraphDigest,
            components: [graph.root, ...graph.children].map((node) => ({
              componentId: node.componentId,
              kind: node.kind as string,
              name: node.name,
              required: node.required,
            })),
          }
        },
        uninstallPackage: async (packageId: string) => {
          const result = await uninstallPackageV1(packageId, {


          })
          // `#765`:真实成功响应 + 一条具名 warning(生产里就是「连接绑定没释放干净」那种)。
          return injectUninstallWarning && result.ok
            ? { ...result, warning: injectUninstallWarning }
            : result
        },
        // D6 片 6b:本机文件条目(preload 的生产形状);本文件不验它,给空列表。
        nativeSources: async (_projectDir?: string) => ({ ok: true as const, rows: [] }),
        setNativeSourceState: async () => ({ ok: true as const }),
        inventoryView: async () => undefined,
        advisoryActive: async () => ({ ids: [], fresh: true }),
        onSessionGrantsEnded: () => () => {},
        // preload 的 ext.onHubViewChanged(preload/types.ts);已安装包行订阅它重读授权状态,这里没有主进程推送。
        onHubViewChanged: () => () => {},
      },
    },
  })

  // `#1594`:扩展包与 Code Puppy 云两组都在连接器页(原「推荐」「云能力」页已收进来)。
  setHubSection("connectors")
  const root = document.createElement("div")
  root.id = "root"
  root.className = "a-ui"
  document.body.append(root)
  // 真实的 toast 视口 —— `flash()` 走 pushToast,不挂视口就什么都渲染不出来。
  // 断言必须落在**用户真能看到的 DOM** 上,而不是「hub 调过 flash」这种内部事实。
  disposals.push(render(() => createComponent(ToastViewport, {}), document.body.appendChild(document.createElement("div"))))
  const dispose = render(
    () =>
      createComponent(ExtensionHub, {
        server: () => undefined,
        open: () => true,
        onClose: () => {},
      }),
    root,
  )
  disposals.push(dispose)
  disposals.push(() => {
    if (previousRoot === undefined) delete process.env.CODEPUPPY_GLOBAL_DIR
    else process.env.CODEPUPPY_GLOBAL_DIR = previousRoot

  })
  await waitFor(() => {
    expect(browseResults.length).toBeGreaterThan(0)
    expectInstallablePackageCards(options?.withCloud ? [CLOUD_PACKAGE_ID] : [])
  })
  return {
    browseResults,
    searchResults,
    detailResults,
    installIntents,
    installResults,
    globalRoot,
    userData,
    updateChecks: () => updateChecks,
  }
}

const flush = () => new Promise((resolvePromise) => setTimeout(resolvePromise, 0))

async function waitFor(assertion: () => void) {
  let failure: unknown
  for (let attempt = 0; attempt < 80; attempt++) {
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

/** 用户真读得到的 toast 里,提到这条 canary 的有几条。判「恰好一条」用它,不判「有没有」。 */
function toastsContaining(canary: string): number {
  return Array.from(document.querySelectorAll(".a-toast"), (node) => node.textContent ?? "").filter((text) =>
    text.includes(canary),
  ).length
}

/** 同上,但只数**常驻**的那些(`data-persistent` 与「装没装拆除定时器」同源,见 Toast.tsx)。 */
function persistentToastsContaining(canary: string): number {
  return Array.from(document.querySelectorAll(".a-toast[data-persistent='true']"), (node) => node.textContent ?? "").filter(
    (text) => text.includes(canary),
  ).length
}

const sleep = (ms: number) => new Promise((resolvePromise) => setTimeout(resolvePromise, ms))

const unavailablePackageIds = [
  "package:renderer-blocked",
  "package:renderer-payload-blocked",
]

// https://github.com/jinjunnn/alpha-web/issues/255 裁决第 1 条取代「分类里可看不可装」旧契约。
function expectInstallablePackageCards(extra: string[] = []) {
  const ids = Array.from(
    document.querySelectorAll("[data-package-card]"),
    (card) => card.getAttribute("data-package-card"),
  )
  expect(ids).toHaveLength(4 + extra.length)
  expect(ids).toEqual(["package:renderer-ready", "package:renderer-prerequisite", MIXED_BUNDLE_PACKAGE_ID, "package:renderer-update", ...extra])
  for (const id of unavailablePackageIds) {
    expect(document.querySelector(`[data-package-card='${id}']`)).toBeNull()
    expect(document.querySelector(`[data-package-detail='${id}']`)).toBeNull()
  }
}

function packageCard(catalogId: string) {
  const card = document.querySelector<HTMLElement>(`[data-package-card="${catalogId}"]`)
  expect(card).toBeInstanceOf(HTMLElement)
  return card!
}

function click(element: Element | null) {
  expect(element).toBeInstanceOf(HTMLElement)
  ;(element as HTMLElement).click()
}

function packageAuthorizationDialog() {
  const body = document.querySelector<HTMLElement>("[data-package-authorization]")
  expect(body).toBeInstanceOf(HTMLElement)
  const dialog = body!.closest<HTMLElement>("[role='dialog']")
  expect(dialog).toBeInstanceOf(HTMLElement)
  return dialog!
}

function expectDialogContract(
  dialog: HTMLElement,
  expected: { capabilities: string[]; prerequisite?: string },
) {
  expect(
    Array.from(dialog.querySelectorAll(".codepuppy-ext-authz-id"), (item) => item.textContent),
  ).toEqual(expected.capabilities)
  expect(
    Array.from(dialog.querySelectorAll("[data-kind='new']"), (item) => item.textContent),
  ).toEqual(expected.capabilities.map(() => zh["codepuppy.ext.authz.chipNew"]))
  const input = dialog.querySelector<HTMLInputElement>(".codepuppy-ext-key-input")
  const button = dialog.querySelector<HTMLButtonElement>(".a-dialog-footer .a-btn:last-child")
  expect(button).toBeInstanceOf(HTMLButtonElement)
  if (!expected.prerequisite) {
    expect(input).toBeNull()
    expect(button!.disabled).toBe(false)
    return
  }
  expect(dialog.querySelector(".codepuppy-ext-key-name")?.textContent).toBe(expected.prerequisite)
  expect(input).toBeInstanceOf(HTMLInputElement)
  expect(input!.type).toBe("password")
  expect(input!.placeholder).toBe(zh["codepuppy.ext.packageKeyPlaceholder"])
  expect(dialog.querySelector(".codepuppy-ext-confirm-keys .codepuppy-ext-confirm-line")?.textContent).toBe(
    zh["codepuppy.ext.packageConfirmEnv"],
  )
  expect(dialog.querySelector(".codepuppy-ext-confirm-keys [role='status']")?.textContent).toBe(
    zh["codepuppy.ext.packageKeysRequired"],
  )
  expect(button!.disabled).toBe(true)
  input!.value = "   "
  input!.dispatchEvent(new Event("input", { bubbles: true }))
  expect(dialog.querySelector(".codepuppy-ext-confirm-keys [role='status']")?.textContent).toBe(
    zh["codepuppy.ext.packageKeysRequired"],
  )
  expect(button!.disabled).toBe(true)
  input!.value = " dialog-contract-secret "
  input!.dispatchEvent(new Event("input", { bubbles: true }))
  expect(dialog.querySelector(".codepuppy-ext-confirm-keys [role='status']")).toBeNull()
  expect(button!.disabled).toBe(false)
}

const waitForPackageAuthorization = (catalogId: string) =>
  waitFor(() =>
    expect(document.querySelector(`[data-package-authorization='${catalogId}']`)).toBeInstanceOf(
      HTMLElement,
    ),
  )

/** 用户把 canary 打进去的那**一个**输入框。canary 扫描只准对这个元素致盲,见 expectNoCanaryAnywhere。 */
let filledSecretInput: HTMLInputElement | null = null

function fillPackageSecret(value: string) {
  const input = packageAuthorizationDialog().querySelector<HTMLInputElement>(".codepuppy-ext-key-input")
  expect(input).toBeInstanceOf(HTMLInputElement)
  input!.value = value
  input!.dispatchEvent(new Event("input", { bubbles: true }))
  filledSecretInput = input!
}

function confirmPackageAuthorization() {
  const dialog = packageAuthorizationDialog()
  const button = dialog.querySelector<HTMLButtonElement>(".a-dialog-footer .a-btn:last-child")
  expect(button).toBeInstanceOf(HTMLButtonElement)
  expect(button!.disabled).toBe(false)
  click(button)
  expect(dialog.getAttribute("aria-busy")).toBe("true")
  expect(button!.disabled).toBe(true)
  expect(dialog.querySelector(".a-dialog-close")).toBeNull()
}

function cancelPackageAuthorization() {
  click(packageAuthorizationDialog().querySelector(".a-dialog-footer .a-btn:first-child"))
}

const consoleMethods = ["log", "warn", "error", "info", "debug"] as const

function captureConsole() {
  const output: unknown[] = []
  const originals = consoleMethods.map((method) => console[method])
  consoleMethods.forEach((method) => {
    console[method] = (...values: unknown[]) => {
      output.push(...values)
    }
  })
  return {
    output,
    restore: () =>
      consoleMethods.forEach((method, index) => {
        console[method] = originals[index]!
      }),
  }
}

/**
 * 展开成可扫描的字符串。带深度预算继续下潜 —— 只看一层的话,
 * `console.debug("intent", { catalogId, grants: { secrets } })` 这种最像真实回归的形状会整个溜掉。
 * `Error` 取 message:`console.error(new Error(secret))` 同理不能漏。
 */
function ownScalarValues(value: unknown, depth = 4): string[] {
  if (value === null || value === undefined) return []
  if (typeof value !== "object") return typeof value === "function" ? [] : [String(value)]
  if (depth <= 0) return []
  if (value instanceof Error) return [value.message, ...ownScalarValues({ ...value }, depth - 1)]
  if (value instanceof Map)
    return Array.from(value.entries()).flatMap(([k, v]) => [
      ...ownScalarValues(k, depth - 1),
      ...ownScalarValues(v, depth - 1),
    ])
  if (value instanceof Set) return Array.from(value).flatMap((v) => ownScalarValues(v, depth - 1))
  if (!Array.isArray(value) && Object.getPrototypeOf(value) !== Object.prototype) return []
  return Reflect.ownKeys(value).flatMap((key) => {
    const descriptor = Object.getOwnPropertyDescriptor(value, key)
    if (!descriptor || !("value" in descriptor)) return [String(key)]
    return [String(key), ...ownScalarValues(descriptor.value, depth - 1)]
  })
}

function expectNoCanaryAnywhere(canary: string, consoleOutput: unknown[]) {
  // 遮蔽是必要的:用户刚打进去的 canary 就在那个框里,不遮蔽会自己撞自己。
  // 但只准遮蔽**用户真正写入的那一个元素**,不能按 `.codepuppy-ext-key-input[type=password]`
  // 选择器一刀切 —— 那恰好是唯一合法装密钥的 class,生产若把明文渲进第二个同 class 的框,
  // 扫描器会先把它一并清空,泄漏就此隐形(「破坏它 = 破坏观测它」)。
  // 按身份遮蔽之后,任何**别的**元素带着 canary 都会被下面的属性/value 扫描抓到。
  const masked = filledSecretInput?.isConnected ? filledSecretInput : null
  const maskedValue = masked?.value
  if (masked) masked.value = ""
  try {
    document.querySelectorAll("*").forEach((element) => {
      Array.from(element.attributes).forEach((attribute) =>
        expect(attribute.value).not.toContain(canary),
      )
      const value = Reflect.get(element, "value")
      if (typeof value === "string") expect(value).not.toContain(canary)
    })
    expect(document.body.innerHTML).not.toContain(canary)
    consoleOutput.forEach((value) =>
      expect(ownScalarValues(value).join("\n")).not.toContain(canary),
    )
    Reflect.ownKeys(globalThis).forEach((key) => {
      const descriptor = Object.getOwnPropertyDescriptor(globalThis, key)
      expect(
        descriptor && "value" in descriptor
          ? [String(key), ...ownScalarValues(descriptor.value)].join("\n")
          : String(key),
      ).not.toContain(canary)
    })
  } finally {
    if (masked && maskedValue !== undefined) masked.value = maskedValue
  }
}

function expectSafeView(value: unknown) {
  const view = value as CatalogPackageViewV1
  expect(Object.keys(view).sort()).toEqual([
    "action",
    "catalogId",
    "components",
    ...(view.ownership ? ["ownership"] : []),
    "prerequisites",
    "presentation",
    "verdict",
  ])
  for (const component of view.components)
    expect(Object.keys(component).sort()).toEqual([
      "componentId",
      "included",
      "kind",
      "required",
      "role",
      "skipReasonCode",
    ])
  expect(Object.keys(view.action).sort()).toEqual(["enabled", "kind", "reasonCode"])
  expect(Object.keys(view.prerequisites).sort()).toEqual(["items", "status"])
  for (const item of view.prerequisites.items)
    expect(Object.keys(item).sort()).toEqual(["label", "prerequisiteId", "required"])
  expect(view.presentation.displayName).toEqual(expect.any(String))
  expect(view.presentation.description).toEqual(expect.any(String))
  expect(view.presentation.version).toEqual(expect.any(String))
}

afterEach(async () => {
  await currentLedger?.close()
  currentLedger = undefined
  for (const tmp of fixtureDirectories.splice(0)) rmSync(tmp, { recursive: true, force: true })
  // `#771`:咽喉推的 warning toast 现在是**常驻**的 —— 它不会自己走,而 toast store 是模块
  // 单例,`replaceChildren()` 只擦 DOM 不清 store。不在这里排空,下一条用例挂上新视口时会把
  // 上一条留下的 toast 一起渲染出来。走用户真实的关闭路径(点 ×),不去碰 store 内部。
  for (const close of document.body.querySelectorAll<HTMLElement>(".a-toast-x")) close.click()
  disposals.splice(0).forEach((dispose) => dispose())
  document.body.replaceChildren()
})
afterAll(() => GlobalRegistrator.unregister())

async function installDirect(harness: Awaited<ReturnType<typeof mountHarness>>, id = "package:renderer-ready") {
  click(packageCard(id).querySelector("button"))
  await waitFor(() => expect(harness.installResults.at(-1)).toMatchObject({ ok: true }))
  await waitFor(() => expect(document.querySelector(`[data-installed-package="${id}"]`)).toBeInstanceOf(HTMLElement))
}
async function openManagement(id: string) {
  click(document.querySelector(`[data-installed-package="${id}"] [data-more]`))
  click(document.querySelector('[data-menu-item="manage"]'))
  // #2000:管理页是「工具 / 设置」两页(样张 #hub-stage-status)。
  await waitFor(() => expect(document.querySelector('[data-package-detail] [data-detail-tab]')).toBeInstanceOf(HTMLElement))
  await openSettingsTab()
}
/** #2000:管理页的账户、能力与「关于」在「设置」页(样张 #hub-stage-status)。 */
async function openSettingsTab() {
  await waitFor(() => expect(document.querySelector('[data-package-detail] [data-detail-tab]')).toBeInstanceOf(HTMLElement))
  // 没有工具的包(只有技能、助手)没有页签,直接是设置。
  const tab = Array.from(document.querySelectorAll<HTMLElement>('[data-package-detail] [role="tab"]')).find((node) => node.textContent === "设置")
  if (tab) for (const type of ["pointerdown", "mousedown", "pointerup", "mouseup", "click"]) tab.dispatchEvent(new MouseEvent(type, { bubbles: true, button: 0 }))
  await waitFor(() => expect(document.querySelector('[data-package-detail] [data-detail-tab="settings"]')).toBeInstanceOf(HTMLElement))
}

async function removeManaged() {
  click(document.querySelector('[data-package-detail] [data-more]'))
  click(document.querySelector('[data-menu-item="remove-package"]'))
}
async function openToken() {
  // 账户段只在读到账户项之后才画 —— 先等它出现再点。#2000 UX-03:打开的是安装后同一个密钥框。
  await waitFor(() => expect(document.querySelector('[data-package-secret]')).toBeInstanceOf(HTMLElement))
  click(document.querySelector('[data-package-secret]'))
  await waitFor(() => expect(document.querySelector('[data-stage-api-key] input[type="password"]')).toBeInstanceOf(HTMLInputElement))
}
function fillManagementToken(value: string) {
  filledSecretInput = document.querySelector<HTMLInputElement>('[data-stage-api-key] input[type="password"]')!
  filledSecretInput.value = value
  filledSecretInput.dispatchEvent(new Event("input", { bubbles: true }))
}
const saveBlocked = () => { const save = document.querySelector<HTMLButtonElement>("[data-stage-save]"); return !!save && (save.disabled || save.getAttribute("aria-disabled") === "true") }
async function saveManagementToken() {
  await waitFor(() => expect(saveBlocked()).toBe(false))
  click(document.querySelector("[data-stage-save]"))
}

describe("package detail production renderer path", () => {
  test("registered catalog read handlers feed the real card and detail with safe-view values only", async () => {
    const harness = await mountHarness()
    const browse = harness.browseResults.at(-1) as {
      catalog: { packages: CatalogPackageViewV1[] }
    }
    expect(Object.keys(browse).sort()).toEqual([
      "catalog",
      "channel",
      "fetchedAt",
      "source",
      "version",
      "via",
    ])
    expect(Object.keys(browse.catalog).sort()).toEqual(["entries", "packages", "version"])
    browse.catalog.packages.forEach(expectSafeView)

    for (const expected of [
      {
        catalogId: "package:renderer-ready",
        verdict: "compatible",
        prerequisite: "ready",
        action: "+",
      },
      {
        catalogId: "package:renderer-prerequisite",
        verdict: "compatible",
        prerequisite: "required-action",
        action: "+",
      },
      {
        catalogId: "package:renderer-update",
        verdict: "update-required",
        prerequisite: "ready",
        action: zh["codepuppy.ext.packageActionUpdateCodePuppy"],
      },
    ]) {
      const view = browse.catalog.packages.find((view) => view.catalogId === expected.catalogId)
      expect(view).toMatchObject({
        catalogId: expected.catalogId,
        verdict: expected.verdict,
        prerequisites: { status: expected.prerequisite },
      })
      if (expected.verdict !== "compatible") {
        expect(view!.action.kind).toBe(expected.verdict === "update-required" ? "update-codepuppy" : "none")
        expect(packageCard(expected.catalogId).textContent).toContain(zh["codepuppy.ext.packageVerdictUpdateRequired"])
        continue
      }
      // `#1594` AC3:行上只有名称、一行描述、一个动作 —— 兼容判定与前置状态不再是行上的标签,只留作行的属性。
      const card = packageCard(expected.catalogId)
      expect({
        catalogId: card.getAttribute("data-package-card"),
        prerequisite: card.getAttribute("data-prerequisite"),
        action: card.querySelector("button[data-iact]") ? "+" : card.querySelector("button")?.textContent?.trim(),
      }).toEqual({ catalogId: expected.catalogId, prerequisite: expected.prerequisite, action: expected.action })
      expect(card.querySelectorAll("button")).toHaveLength(1)
      expect(card.querySelector("[data-verdict], .codepuppy-ext-package-state, .codepuppy-ext-chip, .codepuppy-ext-meta")).toBeNull()
      // `#1594` AC6:前置条件未就绪 ⇒ 描述换成缺什么(逐项取 main 安全视图的 label),动作是「设置」;
      // 「需要先处理」「处理前置条件」不再出现在行上。
      expect(card.querySelector(".codepuppy-ext-kit-desc")?.textContent).toBe(view!.presentation.description)
      expect(card.textContent).not.toContain("需要先处理")
      expect(card.textContent).not.toContain("处理前置条件")
    }

    const search = document.querySelector<HTMLInputElement>(".codepuppy-ext-search input")
    expect(search).toBeInstanceOf(HTMLInputElement)
    search!.value = "package:renderer-update"
    search!.dispatchEvent(new Event("input", { bubbles: true }))
    // #2000 UX-01(冻结稿 #shell-hub):搜索先列本页的匹配 —— 「需要更新 Code Puppy」那一行的说明就是这几个字,
    // 所以只有它;各来源没有这个包。
    await waitFor(() =>
      expect(
        Array.from(document.querySelectorAll("[data-package-card]")).map(
          (card) => card.getAttribute("data-package-card"),
        ),
      ).toEqual(["package:renderer-update"]),
    )
    await waitFor(() => expect(harness.searchResults.at(-1)).toMatchObject({ query: "package:renderer-update", candidates: [] }))
    expect(harness.searchResults.at(-1)!.sources).toHaveLength(5)
    expect(document.querySelector('[data-source-candidate="package:renderer-update"]')).toBeNull()
    expect(document.querySelector("[data-package-detail='package:renderer-update']")).toBeNull()
    search!.value = "Generic Remote MCP · 本地化"
    search!.dispatchEvent(new Event("input", { bubbles: true }))
    // Existing unified-search debounce is 250ms; observe its actual source rows.
    await sleep(300)
    // #2000 UX-01:目录里的这两个包已作为本页结果列在上面(按本地化名字匹配),来源结果不再重复它们。
    await waitFor(() => expect(Array.from(document.querySelectorAll("[data-page-search-results] [data-package-card]"), row => row.getAttribute("data-package-card")))
      .toEqual(["package:renderer-ready", "package:renderer-prerequisite"]))
    await waitFor(() => expect(harness.searchResults.at(-1)?.query).toBe("Generic Remote MCP · 本地化"))
    expect(harness.searchResults.at(-1)!.candidates.map((candidate) => candidate.id)).toEqual(["package:renderer-ready", "package:renderer-prerequisite"])
    expect(document.querySelectorAll("[data-source-candidate]")).toHaveLength(0)
    search!.value = ""
    search!.dispatchEvent(new Event("input", { bubbles: true }))
    await waitFor(expectInstallablePackageCards)

    click(packageCard("package:renderer-ready"))
    await waitFor(() =>
      expect(
        document.querySelector("[data-package-detail='package:renderer-ready']"),
      ).toBeInstanceOf(HTMLElement),
    )
    await waitFor(() => expect(harness.detailResults.length).toBeGreaterThan(0))
    expectSafeView(harness.detailResults.at(-1))

    const safeWire = JSON.stringify({
      packages: browse.catalog.packages,
      detail: harness.detailResults.at(-1),
    })
    for (const forbidden of [
      "payloadRef",
      "headersTemplate",
      "requiredSecrets",
      "REQ128_RENDERER_SECRET_CANARY",
      "REQ128_RENDERER_PAYLOAD_CANARY",
      "https://",
    ])
      expect(safeWire).not.toContain(forbidden)

    const detail = document.querySelector("[data-package-detail]")!
    expect(detail.querySelector("h2")?.textContent).toBe("Generic Remote MCP · 本地化")
    expect(detail.querySelector(".codepuppy-ext-dabout")?.textContent).toBe(
      "Generic Phase 1 compiler corpus input.",
    )
    expect(detail.querySelector(".codepuppy-ext-dhead-t .codepuppy-ext-chip")?.textContent).toBe(
      zh["codepuppy.ext.packageSourceRemote"],
    )
    expect(detail.querySelector(".codepuppy-ext-dhead-meta span")?.textContent?.trim()).toBe(
      `${zh["codepuppy.ext.detailVersion"]} 1.0.2`,
    )
    expect(
      Array.from(detail.querySelectorAll(".codepuppy-ext-dsec-t")).map(
        (heading) => heading.textContent,
      ),
    ).toEqual([
      zh["codepuppy.ext.detailAbout"],
      zh["codepuppy.ext.packageInstallability"],
      zh["codepuppy.ext.packageComponentsTitle"],
      zh["codepuppy.ext.packageReasonTitle"],
      zh["codepuppy.ext.packageActions"],
    ])
    expect(
      Array.from(detail.querySelectorAll(".codepuppy-ext-dsec")).map(
        (section) => section.textContent,
      ),
    ).toEqual([
      expect.stringContaining("Generic Phase 1 compiler corpus input."),
      expect.stringContaining(
        zh["codepuppy.ext.packageVerdictCompatible"],
      ),
      expect.stringContaining(
        zh["codepuppy.ext.packagePrerequisiteReady"],
      ),
      expect.stringContaining(
        zh["codepuppy.ext.packageReasonCompatible"],
      ),
      expect.stringContaining(
        zh["codepuppy.ext.packageActionInstall"],
      ),
    ])

  })

  /**
   * `#697` 第 5 跳 + 第二个 preview 面。`#749` 让安全视图带上了逐组件的 `components[]`
   * (含 `skipReasonCode`),但在此之前 renderer **一处都没渲染**:`rg skipReasonCode
   * packages/ui-mac/src/renderer` 零命中,三个 skip token 在 en/zh 里没有任何文案。于是
   * 「让用户在每一步被告知同一件事」在任何一步都没兑现。
   *
   * 这条用例走的是生产 ExtensionHub → ExtensionDetail → 授权确认屏,断言的是**用户看得到的
   * 那句话**:不会安装的组件出现在详情页与确认屏,并带着同一个具名原因。
   */
  test("detail lists every component and skipped reason while plus no longer opens an installation wall", async () => {
    const harness = await mountHarness()
    click(packageCard(MIXED_BUNDLE_PACKAGE_ID))
    await waitFor(() => expect(document.querySelector('[data-package-detail]')).toBeInstanceOf(HTMLElement))
    const rows = Array.from(document.querySelectorAll('[data-package-component]'))
    expect(new Set(rows.map(row => row.getAttribute("data-package-component")))).toEqual(new Set([ROOT_AGENT_ID, LEAF_SKILL_ID, LEAF_MCP_ID, LEAF_COMMAND_ID]))
    expect(rows.map(row => row.querySelector(".codepuppy-ext-package-component-state")?.textContent)).toEqual(Array(4).fill(zh["codepuppy.ext.packageComponentIncluded"]))
    expect(rows.some(row => row.querySelector(".codepuppy-ext-package-component-why"))).toBe(false)
    click(document.querySelector('.codepuppy-ext-crumb-link'))
    click(packageCard("package:renderer-ready").querySelector('button'))
    await waitFor(() => expect(harness.installResults.at(-1)).toMatchObject({ ok: true }))
    expect(document.querySelector('[data-package-authorization]')).toBeNull()
    expect(document.body.textContent).not.toContain(zh["codepuppy.ext.confirmInstall"])
  })

  test("a named warning on direct package install reaches the user surface", async () => {
    const harness = await mountHarness({ injectInstallWarning: "PACKAGE_INSTALL_WARNING_r2" })
    await installDirect(harness)
    expect(harness.installResults.at(-1)).toMatchObject({ ok: true, warning: "PACKAGE_INSTALL_WARNING_r2" })
    await waitFor(() => expect(toastsContaining(zh["codepuppy.ext.error.warningUnknown"])).toBe(1))
    expect(persistentToastsContaining(zh["codepuppy.ext.error.warningUnknown"])).toBe(1)
    await flush()
    expect(toastsContaining(zh["codepuppy.ext.error.warningUnknown"])).toBe(1)
  })

  test("a named warning on package removal reaches the user once from the management menu", async () => {
    const harness = await mountHarness({ injectUninstallWarning: "PACKAGE_REMOVE_WARNING_r2" })
    await installDirect(harness)
    await openManagement("package:renderer-ready")
    await removeManaged()
    await waitFor(() => expect(readPackageGraphs(harness.globalRoot)).toEqual({ ok: true, packageGraphs: [] }))
    expect(dataLayerPackageUninstalls).toEqual(["package:renderer-ready"])
    await waitFor(() => expect(toastsContaining(zh["codepuppy.ext.error.warningUnknown"])).toBe(1))
    await flush()
    expect(toastsContaining(zh["codepuppy.ext.error.warningUnknown"])).toBe(1)
  })

  test("the uninstall warning stays put instead of expiring with the toast timer", async () => {
    const harness = await mountHarness({ injectUninstallWarning: "PERSISTENT_UNINSTALL_WARNING_2c8b4e" })
    await installDirect(harness)
    await openManagement("package:renderer-ready")
    await removeManaged()
    await waitFor(() => expect(readPackageGraphs(harness.globalRoot)).toEqual({ ok: true, packageGraphs: [] }))
    await waitFor(() => expect(persistentToastsContaining(zh["codepuppy.ext.error.warningUnknown"])).toBe(1))
    const control = "TRANSIENT_CONTROL_TOAST_9d10f7"
    pushToast({ kind: "info", title: control })
    expect(toastsContaining(control)).toBe(1)
    expect(persistentToastsContaining(control)).toBe(0)
    await sleep(4600)
    await flush()
    expect(toastsContaining(control)).toBe(0)
    expect(toastsContaining(zh["codepuppy.ext.error.warningUnknown"])).toBe(1)
  }, 20000)

  test("direct install exposes one package row and its menu removes the installed graph once", async () => {
    const harness = await mountHarness()
    await installDirect(harness)
    expect(readPackageLedgerStateV1(harness.globalRoot)).toMatchObject({ ok: true, packageGraphs: [{ packageId: "package:renderer-ready" }] })
    expect(document.querySelectorAll('[data-installed-package="package:renderer-ready"]')).toHaveLength(1)
    expect(document.querySelector('[data-package-card="package:renderer-ready"]')).toBeNull()
    await openManagement("package:renderer-ready")
    await removeManaged()
    await waitFor(() => expect(document.querySelector('[data-installed-package="package:renderer-ready"]')).toBeNull())
    expect(dataLayerPackageUninstalls).toEqual(["package:renderer-ready"])
  })

  test("detail plus commits once without preview authorization and returns the same package management page", async () => {
    const harness = await mountHarness()
    click(packageCard("package:renderer-ready"))
    await waitFor(() => expect(document.querySelector('[data-package-detail] .codepuppy-ext-dsub button')).toBeInstanceOf(HTMLElement))
    click(document.querySelector('[data-package-detail] .codepuppy-ext-dsub button'))
    await waitFor(() => expect(harness.installResults.at(-1)).toMatchObject({ ok: true }))
    await waitFor(() => expect(document.querySelector('[data-package-detail="package:renderer-ready"] [data-detail-tab]')).toBeInstanceOf(HTMLElement))
    // 名称下有说明行(冻结稿 #hub-manage),来源与列表行相同。
    expect(document.querySelector('[data-package-detail] .codepuppy-ext-dabout')?.textContent?.trim()).not.toBe("")
    // 没有账户 / 凭据的包不画账户段。
    expect(document.querySelector('[data-package-detail]')?.textContent).not.toContain(zh["codepuppy.ext.packageAccounts"])
    expect(harness.installIntents).toEqual([{ catalogId: "package:renderer-ready" }])
    expect(document.querySelector('[data-package-authorization]')).toBeNull()
    // Nothing is left to supply, so the package is on as soon as it is installed.
    expect(installedPackages().find(pkg => pkg.manifest.id === "package:renderer-ready")).toMatchObject({ enabled: true })
  })

  test("installed secret entry writes the declared prerequisite to dedicated storage while off and on", async () => {
    for (const state of ["disabled", "enabled"] as const) {
      const harness = await mountHarness()
      await installDirect(harness, "package:renderer-prerequisite")
      await extensions.setPackageState({ packageId: "package:renderer-prerequisite", state })
      await openManagement("package:renderer-prerequisite")
      await waitFor(() => expect(document.querySelector('[data-package-detail]')?.textContent).toContain(zh["codepuppy.ext.packageAccounts"]))
      await openToken()
      fillManagementToken(secretCanary)
      expectNoCanaryAnywhere(secretCanary, consoleOutput)
      await saveManagementToken()
      await waitFor(() => expect(document.querySelector('[data-stage-api-key]')).toBeNull())
      const file = currentLedger!.store.read(db => String(db.prepare("SELECT credential_path FROM package_secrets").get()!.credential_path))
      expect(readFileSync(file, "utf8")).toBe(secretCanary)
      expect(statSync(file).mode & 0o777).toBe(0o600)
      expect(readFileSync(currentLedger!.paths.runtimeSnapshot, "utf8")).not.toContain(secretCanary)
      expectNoCanaryAnywhere(secretCanary, consoleOutput)
      const ledger = readPackageLedgerStateV1(harness.globalRoot)
      expect(ledger.ok && ledger.records[0]?.desiredState).toBe(state)
      expect(harness.installIntents).toHaveLength(1)
      for (const dispose of disposals.splice(0)) dispose()
      document.body.replaceChildren()
    }
  })

  test("existing capability grants do not add an installation confirmation", async () => {
    const harness = await mountHarness({ preauthorized: true })
    await installDirect(harness, "package:renderer-prerequisite")
    expect(harness.installIntents).toEqual([{ catalogId: "package:renderer-prerequisite" }])
    expect(JSON.stringify(harness.installIntents)).not.toContain("authorization")
    expect(document.querySelector('[data-package-authorization]')).toBeNull()
  })

  test("closing token entry clears transient input and leaves installed content ready to continue", async () => {
    const harness = await mountHarness()
    await installDirect(harness, "package:renderer-prerequisite")
    await openManagement("package:renderer-prerequisite")
    await openToken()
    const input = document.querySelector<HTMLInputElement>('[data-stage-api-key] input[type="password"]')!
    expect(input.value).toBe("")
    // 样张 #hub-stage-api-key:密钥必填,没填之前「保存」点不了。
    expect(saveBlocked()).toBe(true)
    fillManagementToken(secretCanary)
    click(document.querySelector("[data-stage-cancel]"))
    await waitFor(() => expect(document.querySelector('[data-stage-api-key]')).toBeNull())
    expect(readPackageLedgerStateV1(harness.globalRoot)).toMatchObject({ ok: true, packageGraphs: [{ packageId: "package:renderer-prerequisite" }] })
    expect(existsSync(join(layoutPaths(harness.userData).mcpSecrets, "generic-remote"))).toBe(false)
    await openToken()
    expect(document.querySelector<HTMLInputElement>('[data-stage-api-key] input[type="password"]')?.value).toBe("")
    expectNoCanaryAnywhere(secretCanary, consoleOutput)
    expect(harness.installIntents).toHaveLength(1)
  })

  test("failed credential write leaves installed package and saved token unchanged without reinstalling", async () => {
    const harness = await mountHarness()
    await installDirect(harness, "package:renderer-prerequisite")
    await openManagement("package:renderer-prerequisite")
    await openToken()
    fillManagementToken(secretCanary)
    await saveManagementToken()
    await waitFor(() => expect(document.querySelector('[data-stage-api-key]')).toBeNull())
    await openToken()
    const original = currentLedger!.store.mutate.bind(currentLedger!.store)
    const failure = spyOn(currentLedger!.store, "mutate").mockImplementation((op, prepare, commit) => original(op, prepare, (db, staged) => { commit(db, staged); throw Error("injected credential commit failure") }))
    fillManagementToken("invalid-replacement-canary-r2")
    await saveManagementToken()
    // 写没成:框里说一句并给「重试」,已存的令牌不变。
    await waitFor(() => expect(document.querySelector('[data-stage-api-key] [role="alert"]')).toBeInstanceOf(HTMLElement))
    expect(document.querySelector("[data-stage-retry]")).toBeInstanceOf(HTMLElement)
    failure.mockRestore()
    const file = currentLedger!.store.read(db => String(db.prepare("SELECT credential_path FROM package_secrets").get()!.credential_path))
    expect(readFileSync(file, "utf8")).toBe(secretCanary)
    expect(document.body.textContent).not.toContain("invalid-replacement-canary-r2")
    expect(harness.installIntents).toHaveLength(1)
  })

  test("direct install transport and declared failure are said once (toast), leave no content and permit retry", async () => {
    for (const options of [{ rejectPreviewOnce: true }, { failPreviewOnce: true }]) {
      const harness = await mountHarness(options)
      click(packageCard("package:renderer-ready").querySelector('button'))
      // #2000(样张 #hub-stage-install):卡上不钉错误;失败经提示条说一次,卡回到可再装的样子。
      await waitFor(() => expect(document.querySelector('.a-toast[data-kind="error"]')).toBeInstanceOf(HTMLElement))
      expect(packageCard("package:renderer-ready").querySelector('[role="alert"]')).toBeNull()
      expect(readPackageGraphs(harness.globalRoot)).toEqual({ ok: true, packageGraphs: [] })
      expect(document.querySelector('[data-package-authorization]')).toBeNull()
      // 安装结束:「正在安装」换回可再点的按钮。
      await waitFor(() => expect(packageCard("package:renderer-ready").querySelector("button[data-iact]")).toBeInstanceOf(HTMLElement))
      await installDirect(harness)
      expect(harness.installIntents).toHaveLength(2)
      for (const dispose of disposals.splice(0)) dispose()
      document.body.replaceChildren()
    }
  })

  test("future packages display the update message without blocking localized siblings", async () => {
    const harness = await mountHarness()
    const future = packageCard("package:renderer-update")
    expect(future.textContent).toContain("需要更新 Code Puppy")
    expect(packageCard("package:renderer-ready").textContent).toContain("本地化")
    click(future.querySelector("button"))
    await waitFor(() => expect(harness.updateChecks()).toBe(1))
    expect(harness.installIntents).toEqual([])
    await installDirect(harness)
    expect(harness.installResults.at(-1)).toMatchObject({ ok: true })
  })

  // REQ-235 AC1 客户端半场:一个 cloud@1 签名包在「云能力」分区与 legacy 云条目并列出现,点开后
  // 详情页按 main 投影的描述画表单。走的是真 hub 卡片 → 真 detail IPC → 生产 evaluator。
  test("a cloud capability package is listed in the cloud section beside legacy entries and its detail renders the described form", async () => {
    const harness = await mountHarness({ withCloud: true })
    setHubSection("connectors")
    await waitFor(() => expect(document.querySelector(`[data-package-card="${CLOUD_PACKAGE_ID}"]`)).toBeInstanceOf(HTMLElement))
    // `#1594`:原「云能力」页 = 连接器页的「Code Puppy 云」组。组里只有 cloud 包,不是把所有可装包都倒进来。
    expect(
      Array.from(document.querySelectorAll("[data-group='cloud'] [data-package-card]"), (card) => card.getAttribute("data-package-card")),
    ).toEqual([CLOUD_PACKAGE_ID])
    click(packageCard(CLOUD_PACKAGE_ID))
    await waitFor(() => expect(document.querySelector(`[data-package-detail="${CLOUD_PACKAGE_ID}"] [data-cloud-form]`)).toBeInstanceOf(HTMLElement))
    const form = document.querySelector<HTMLElement>("[data-cloud-form]")!
    expect(form.getAttribute("data-cloud-form")).toBe("image-generation")
    expect(Array.from(form.querySelectorAll("[data-cloud-field]"), (node) => node.getAttribute("data-cloud-field"))).toEqual([
      "prompt",
    ])
    expect(form.querySelector('[data-cloud-field="format"]')).toBeNull()
    // 夹具未登录 ⇒ cloudReady 为假 ⇒ 表单可看不可发,与 legacy 云条目同一条门控。
    expect(form.querySelector<HTMLButtonElement>("[data-cloud-form-submit]")!.disabled).toBe(true)
    expect(form.textContent).toContain(zh["codepuppy.ext.cloudNeedPlatformNote"])
    // F4:真注册的 detail IPC 返回的就是解码后的描述,逐字(raw 载荷不过 IPC,过的是这一份投影)。
    await waitFor(() => expect(harness.detailResults.length).toBeGreaterThan(0))
    const detail = harness.detailResults.at(-1) as CatalogPackageViewV1
    expect(detail).toMatchObject({ catalogId: CLOUD_PACKAGE_ID, verdict: "compatible" })
    const entry = cloudManifest().entries[0]!
    expect(entry.kind === "cloud" && detail.cloud).toEqual(entry.kind === "cloud" && entry.behavior)
    expect(harness.installIntents).toEqual([])
  })

  // DESIGN-v033-plugins-preview-office §4.5 / R8(`#1955`):已安装云包的管理页由包账本画云表单;
  // 目录不再列出这个包时(`packageDetail` 为 null)表单与组件名照常,说明区如实说「目录里已没有」。
  test("#1955 an installed cloud package's management page renders its cloud form from the ledger, also once the catalog stops listing it", async () => {
    const harness = await mountHarness({ withCloud: true })
    await installDirect(harness, CLOUD_PACKAGE_ID)
    await openManagement(CLOUD_PACKAGE_ID)
    await waitFor(() => expect(document.querySelector(`[data-package-detail="${CLOUD_PACKAGE_ID}"] [data-cloud-form]`)).toBeInstanceOf(HTMLElement))
    const hostName = installedPackages().find(pkg => pkg.manifest.id === CLOUD_PACKAGE_ID)!.entries[0]!.hostName
    expect(Array.from(document.querySelectorAll('[data-package-detail] [data-package-component-group="cloud"] [data-package-component-name]'), node => node.textContent)).toEqual([hostName])
    expect(document.querySelector("[data-package-catalog-gone]")).toBeNull()
    click(document.querySelector(".codepuppy-ext-crumb-link"))
    await waitFor(() => expect(document.querySelector("[data-package-detail]")).toBeNull())
    ;(window.api.ext as unknown as { packageDetail: (catalogId: string) => Promise<null> }).packageDetail = async () => null
    await openManagement(CLOUD_PACKAGE_ID)
    await waitFor(() => expect(document.querySelector("[data-package-catalog-gone]")?.textContent).toBe(zh["codepuppy.ext.packageCatalogGone"]))
    expect(document.querySelector(`[data-package-detail="${CLOUD_PACKAGE_ID}"] [data-cloud-form]`)).toBeInstanceOf(HTMLElement)
    expect(Array.from(document.querySelectorAll('[data-package-detail] [data-package-component-group="cloud"] [data-package-component-name]'), node => node.textContent)).toEqual([hostName])
  })

  // `#1724`:管理页按类型列出每个组件的名字(账本的 hostName),不是计数;连接器没连上时说出服务名与状态;
  // 账本里的密钥需求全部列出、每项一个「必需」徽标。
  test("#1724 the management page names every component under its kind, says an unconnected MCP service is not connected, and lists each secret need", async () => {
    const harness = await mountHarness()
    await installDirect(harness, MIXED_BUNDLE_PACKAGE_ID)
    await openManagement(MIXED_BUNDLE_PACKAGE_ID)
    const ledger = installedPackages().find(pkg => pkg.manifest.id === MIXED_BUNDLE_PACKAGE_ID)!
    const expected = (kind: string) => ledger.entries.filter(item => item.entry.kind === kind).map(item => item.hostName)
    await waitFor(() => expect(document.querySelector('[data-package-detail] [data-package-component-group="skill"]')).toBeInstanceOf(HTMLElement))
    for (const kind of ["agent", "skill", "command", "mcp"]) {
      expect(expected(kind).length).toBeGreaterThan(0)
      expect(Array.from(document.querySelectorAll(`[data-package-detail] [data-package-component-group="${kind}"] [data-package-component-name]`), node => node.textContent)).toEqual(expected(kind))
    }
    expect(document.querySelector("[data-package-detail]")?.textContent).not.toContain(zh["codepuppy.ext.packageComponentCount"].replace("{{count}}", String(expected("skill").length)).replace("{{kind}}", zh["codepuppy.ext.tabSkills"]))
    const mcp = document.querySelector(`[data-package-detail] [data-package-mcp-tools="${expected("mcp")[0]}"]`)!
    expect(mcp.textContent).toContain(expected("mcp")[0]!)
    expect(mcp.textContent).toContain(zh["codepuppy.ext.packageToolsNotConnected"])
    const needs = Array.from(document.querySelectorAll("[data-package-detail] [data-prerequisite-badge]"))
    expect(needs.map(node => node.getAttribute("data-prerequisite-badge"))).toEqual(ledger.manifest.secrets.map(need => need.id))
    for (const [index, need] of ledger.manifest.secrets.entries()) {
      expect(needs[index]!.textContent).toContain(need.label)
      expect(needs[index]!.textContent).toContain(zh["codepuppy.ext.packageRequired"])
    }
  })

  // `#1949`:市场卡片在说明下方列出全部前提,每项一个徽标,不截断;安装前详情用同一个徽标并分出必需与可选。
  test("#1949 / #2000 the market card stays clean; the pre-install detail lists every prerequisite as a badge", async () => {
    const harness = await mountHarness()
    const view = (harness.browseResults.at(-1) as { catalog: { packages: CatalogPackageViewV1[] } }).catalog.packages.find(item => item.catalogId === "package:renderer-prerequisite")!
    expect(view.prerequisites.items.length).toBeGreaterThan(0)
    const badges = (scope: Element) => Array.from(scope.querySelectorAll("[data-prerequisite-badge]"))
    const card = packageCard("package:renderer-prerequisite")
    // #2000(样张 #hub-stage-install):卡上只有图标、名称、一行说明与一个动作 —— 前提徽标挪到详情页。
    expect(badges(card)).toEqual([])
    expect(badges(packageCard("package:renderer-ready"))).toEqual([])
    click(card)
    await waitFor(() => expect(document.querySelector('[data-package-detail="package:renderer-prerequisite"] [data-prerequisite-badge]')).toBeInstanceOf(HTMLElement))
    const detail = document.querySelector('[data-package-detail="package:renderer-prerequisite"]')!
    expect(badges(detail).map(node => node.getAttribute("data-prerequisite-badge"))).toEqual(view.prerequisites.items.map(item => item.prerequisiteId))
    for (const [index, item] of view.prerequisites.items.entries())
      expect(badges(detail)[index]!.textContent).toContain(item.required ? zh["codepuppy.ext.packageRequired"] : zh["codepuppy.ext.packageOptional"])
  })

  test("V2 ownership and presentation: the card says what it does; publisher and support tier are on the detail", async () => {
    const harness = await mountHarness()
    const card = packageCard("package:renderer-ready")
    expect(card.textContent).toContain("本地化")
    const view = (harness.browseResults.at(-1) as { catalog: { packages: CatalogPackageViewV1[] } }).catalog.packages.find(item => item.catalogId === "package:renderer-ready")!
    // #2000(样张 #hub-stage-install):发布者 / 支持级别、分类 · 许可都不在卡上。
    expect(card.textContent).not.toContain(view.ownership!.authored)
    expect(card.textContent).not.toContain(zh[({ "first-party": "codepuppy.ext.supportFirstParty", curated: "codepuppy.ext.supportCurated", community: "codepuppy.ext.supportCommunity" } as const)[view.ownership!.supportTier]])
    expect(card.textContent).not.toContain(view.ownership!.supportTier)
    click(card)
    await waitFor(() => expect(document.querySelector("[data-package-detail]")?.textContent).toContain(view.ownership!.authored))
    expect(document.querySelector("[data-package-detail]")?.textContent).not.toContain(view.ownership!.supportTier)
    expect(harness.installIntents).toEqual([])
  })
})
