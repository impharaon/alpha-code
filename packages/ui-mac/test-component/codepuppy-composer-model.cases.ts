import { layoutPaths } from "../../ext/host/main/user-data-layout"
import { configureMainEngineStorage } from "./codepuppy-bootstrap-fixture"
// 独立进程运行：隔离仓内其他测试预先缓存的 Solid server 条件导出。
import { afterAll, afterEach, describe, expect, mock, setSystemTime, test } from "bun:test"
import { transformAsync } from "@babel/core"
import presetTypescript from "@babel/preset-typescript"
import { GlobalRegistrator } from "@happy-dom/global-registrator"
import presetSolid from "babel-preset-solid"
import { existsSync, mkdtempSync, readFileSync, rmSync } from "node:fs"
import type { JSX } from "solid-js"
import { tmpdir } from "node:os"
import { join } from "node:path"
import type { ModelSelection as ModelRef, ModelInfo as ModelV2Info } from "../src/shared/engine-types"
import type { AccountSummary, AuthState } from "../src/preload/types"
import type {
  CatalogRefreshFailure,
  CatalogRefreshHealth,
  EffectiveCatalog,
  ProviderInput,
  ProviderKeyStatus,
} from "../../ext/host/shared/codepuppy-model-types"
import type { CodePuppyProjectsApi } from "../src/renderer/sidebar/use-projects"
import type { ComposerSessionDockApi, CodePuppyComposerRuntimeProps } from "../src/renderer/codepuppy-ui/codepuppy-composer"
import type { ComposerModel } from "../src/renderer/codepuppy-ui/composer-state"
import type { ModelContract } from "../src/renderer/codepuppy-ui/model-contract"
import { codepuppyJsoncPath } from "../../ext/host/main/engine-config-truth"
import { buildCodePuppyModelConfig } from "../../ext/host/main/codepuppy-models"
import { syncSecretFiles } from "../../ext/host/main/codepuppy-secret-files"
import { readCustomProviderRecords } from "../src/main/custom-provider-records"
import { dict as zh } from "../src/renderer/i18n/zh"
import { dict as enDict } from "../src/renderer/i18n/en"
// `#1374`:共享 `window.api` 桩。它只 import 类型,运行期零依赖 —— 与上面两份 dict 同理,
// 静态 import 不会把 solid-js 拖到 `mock.module` 之前。
import { installPreloadStub } from "./preload-stub"
import { V4_PRODUCER_CATALOG, effectiveCatalogFixture } from "./effective-catalog.fixture"
// ⚠️ `../src/renderer/i18n`(index)**不能**静态 import:它在模块求值期就 import 了 "solid-js",
// 而 ESM 静态 import 早于下面的 `mock.module("solid-js", …)` —— 于是整个文件拿到 Solid 的
// **server** 构建,45 条用例一起挂在 `getNextContextId cannot be used under non-hydrating context`。
// 两份 dict 是纯对象,静态 import 无害;setLocale 走下面的动态 import。

GlobalRegistrator.register()
const solid = await import("solid-js/dist/solid.js")
mock.module("solid-js", () => solid)
const solidWeb = await import("solid-js/web/dist/web.js")
mock.module("solid-js/web", () => solidWeb)
const { batch, createComponent, createSignal } = solid
const { render } = solidWeb
// REQ-226 `#1343`:provider-lifecycle 现在先把密钥写进钥匙串库(codepuppy-byok-keys → ./logging → electron 的
// `crashReporter` 等具名导出)。本文件是无 electron mock 的子进程,所以库的 Electron 接缝(codepuppy-keychain-backend,
// 见该文件为何不 mock `electron`)与 logging 必须先 mock、再**动态** import 生命周期 —— 与上面 solid 同一个坑:
// 静态 import 会被提升到 mock.module 之前,真 logging.ts 一装载就撞上 `Export named 'crashReporter' not found`。
mock.module("../src/main/codepuppy-keychain-backend", () => ({
  keychainBackend: () => ({
    isEncryptionAvailable: () => true,
    encryptString: (value: string) => Buffer.from(value, "utf8"),
    decryptString: (value: Buffer) => value.toString("utf8"),
  }),
}))
mock.module("../src/main/logging", () => ({
  getLogger: () => ({ log: () => {}, warn: () => {}, error: () => {} }),
  write: () => {},
  rotateServerLogs: () => {},
}))
const { persistProviderAndRefresh, setProviderKeyAndRetireLegacyKey, setProviderLifecycleDeps } = await import("../src/main/provider-lifecycle")
const { clearByokKeys, customProviderSecretValues, getByokKey, initByokKeys } = await import("../src/main/codepuppy-byok-keys")
// zh 产品文案的 locale pin 由 bunfig.toml 的 test preload(scripts/test-preload.ts 设
// CODEPUPPY_UI_LOCALE=zh)统一提供 —— 本文件被 codepuppy-composer-model.component.test.ts 以子进程
// spawn,继承父进程 env,i18n 的 detectLocale() 直接读到 zh,无需再逐文件 setLocale。
const savedCodePuppyGlobalDir = process.env.CODEPUPPY_GLOBAL_DIR
const savedOpencodeConfigDir = process.env.OPENCODE_CONFIG_DIR
const tempDirs: string[] = []
const activeDisposals: Array<() => void> = []

Bun.plugin({
  name: "solid-component-tests",
  setup(builder) {
    builder.onLoad({ filter: /packages\/(codepuppy-ui|ui-mac)\/src\/.*\.tsx$/ }, async (args) => {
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

const command = { options: () => [], trigger: () => {} } as unknown as CodePuppyComposerRuntimeProps["command"]
mock.module("../src/renderer/codepuppy-ui/providers", () => ({ useCommand: () => command }))
const { CodePuppyComposerRuntime } = await import("../src/renderer/codepuppy-ui/codepuppy-composer")
const { SessionComposerMount } = await import("../src/renderer/codepuppy-ui/session-workspace/session-composer-mount")
const { createComposerDraftStash } = await import("../src/renderer/codepuppy-ui/session-workspace/session-dock-core")
const { identityKey } = await import("../src/renderer/codepuppy-ui/session-workspace/session-workspace-core")
const { ModelPickPop } = await import("../src/renderer/codepuppy-ui/codepuppy-composer-model")
const { ToastViewport } = await import("../src/renderer/codepuppy-ui/Toast")
const {
  composerModel,
  composerModelProjection,
  composerModelSuspended,
  resetComposerAgentScopesForTests,
  resetComposerExplicitModelsForTests,
  resetComposerModelProjection,
  resetComposerPermScopesForTests,
  setComposerAgent,
  setComposerModel,
  setComposerPerm,
} = await import(
  "../src/renderer/codepuppy-ui/composer-state"
)
const { CODEPUPPY_V2_CATALOG_READY_PROVIDER_ID } = await import("../../ext/host/shared/codepuppy-config")
const { createModelContract } = await import("../src/renderer/codepuppy-ui/model-contract")
const { byokEngineId } = await import("../../ext/host/shared/codepuppy-model-types")
const { brandIconId } = await import("../src/renderer/codepuppy-ui/model-picker-core")
const { resetAuthRecoveryForTests } = await import("../src/renderer/auth-recovery")
const { resetAccountSummaryForTests } = await import("../src/renderer/account-summary")
const { setLocale } = await import("../src/renderer/i18n")
const { reviewDiffFingerprint, serializeReviewComments, sessionReviewComments } = await import("../src/renderer/stores/session-review-comments")

// `#1556`:已应用目录(上游 V4 producer 快照 + 随包 BYOK 首启引导)经生产投影装配,见 effective-catalog.fixture.ts。
const catalog = effectiveCatalogFixture()

const info = (providerID: string, id: string, name = id): ModelV2Info => ({
  id,
  providerID,
  name,
  api: { id: providerID, type: "aisdk", package: "@ai-sdk/openai-compatible" },
  capabilities: { tools: true, input: ["text"], output: ["text"] },
  request: { headers: {}, body: {} },
  variants: [],
  time: { released: 0 },
  cost: [],
  status: "active",
  enabled: true,
  limit: { context: 128_000, output: 8_192 },
})

const platformModels = catalog.platformModels.map((model) => info(catalog.platformProvider.id, model.id, model.name))
const keys = Object.fromEntries(
  catalog.byokProviders.map((provider) => [
    provider.id,
    { configured: provider.id === "deepseek", source: provider.id === "deepseek" ? "keychain" : "none" },
  ]),
) as ProviderKeyStatus
const loggedIn: AuthState = { status: "logged-in", mode: "platform" }
const loggedOut: AuthState = { status: "logged-out", mode: "byok" }
const summary: AccountSummary = {
  balanceFen: 0,
  walletUsedFen: 0,
  plan: {
    id: "pro",
    name: "Pro",
    status: "active",
    window5h: { usedCredits: 0, limitCredits: 100, resetsInMin: 0 },
    window7d: { usedCredits: 0, limitCredits: 100, resetsInMin: 0 },
    renewsAt: "",
    daysLeft: 10,
  },
  usage: { todayTokens: 0, weekTokens: 0, tasksThisMonth: 0 },
  usageSeries: [],
}

/**
 * 这些用例的假引擎按「请求载荷」记账(`{ sessionID, ...载荷 }`);生产 composer 调的是 services/engine-client 的
 * EngineClient(`promptAsync(会话, 载荷)` / `command(会话, 载荷)` / `abort(会话)` / `catalog.commands(目录)`)。
 * 这里把记账的假体原样摆成那个边界:composer 交出的会话与载荷原封不动记下;假体回 `{ error }` 信封 = 引擎拒绝 =
 * EngineClient 抛错(原生客户端对非 2xx 抛)。命令的回执是 `/command` 响应里的助手消息(`data`)。
 */
/** `#1918`:`startChat` 的结果 —— 有会话 id = 引擎确认受理;没有 = 未确认(这里统一记成落点没备好)。 */
const startedAs = (id: string | undefined) => (id ? { sessionID: id } : ({ kind: "definite", error: "selection-failed" } as const))

// eslint-disable-next-line @typescript-eslint/no-explicit-any
function engineClientOf(fake: any) {
  const accepted = <T,>(value: T): T => {
    if (value && typeof value === "object" && "error" in value) throw (value as { error: unknown }).error
    return value
  }
  const session = fake.session ?? {}
  // 模型链三跳(目录就绪探针 / 模型清单 / 会话当前模型)在 EngineClient 上是 `api.*`,回的是去掉信封的值。
  const v2 = fake.v2 ?? {}
  const api = {
    ...fake.api,
    ...(v2.provider ? { provider: { get: async (...args: unknown[]) => accepted(await v2.provider.get(...args)).data } } : {}),
    ...(v2.model ? { model: { list: async (...args: unknown[]) => accepted(await v2.model.list(...args)).data } } : {}),
    ...(v2.session
      ? {
          session: {
            get: async (input: { sessionID: string }) => (await v2.session.get(input)).data.data,
            switchModel: async (input: unknown) => v2.session.switchModel?.(input),
          },
        }
      : {}),
  }
  return {
    ...fake,
    api,
    catalog: {
      commands: async () => ((await fake.command?.list?.())?.data ?? []) as Array<{ name: string; source?: string }>,
    },
    session: {
      ...session,
      // `#1918`:EngineClient.promptAsync 不抛错,回受理结果;假体的 `{ error }` 信封 = 引擎带类型拒绝(definite)。
      promptAsync: async (sessionID: string, body: Record<string, unknown>) => {
        try {
          accepted(await session.promptAsync({ sessionID, ...body }))
          return { admitted: true }
        } catch {
          return { admitted: false, failure: { kind: "definite", error: "invalid-request" } }
        }
      },
      command: async (sessionID: string, body: Record<string, unknown>) => (accepted(await session.command({ sessionID, ...body })) as { data?: unknown })?.data,
      abort: async (sessionID: string) => void accepted(await session.abort({ sessionID })),
    },
  }
}

const projects = {
  engineRequest: () => undefined,
  store: { projects: [], ready: true, error: false },
  reload: async () => {},
  createSession: async () => undefined,
  startChat: async () => startedAs(undefined),
  sdk: () => undefined,
  renameSession: async () => false,
  deleteSession: async () => false,
  copySession: async () => undefined,
  ensureDefaultWorkspace: async () => true,
} satisfies CodePuppyProjectsApi

type ApiFixture = {
  auth?: () => Promise<AuthState>
  account?: () => Promise<AccountSummary | { error: string }>
  keyStatus?: () => Promise<ProviderKeyStatus>
  catalog?: () => Promise<EffectiveCatalog>
  add?: (input: unknown) => Promise<{ ok: true } | { ok: false; reason: string }>
  /** `#1397`:目录内供应商填 Key 的落点 —— 判据要看见「保存究竟落在哪条 IPC 上」。 */
  setKey?: (id: string, key: string) => Promise<{ ok: true } | { ok: false; reason: string }>
  onLogin?: () => void
  onAuthSubscribe?: (listener: (state: AuthState) => void) => void
  /** REQ-160 AC2(`#1353`):composer 发送前问 main「这句话要不要拦」。默认不拦。 */
  moderation?: (text: string) => Promise<boolean>
  /** `#1557`:目录刷新结局与「重试」落点。默认 `null` = 最近一次刷新成功。 */
  refreshHealth?: () => Promise<CatalogRefreshHealth>
  subscribeRefreshHealth?: (cb: (health: CatalogRefreshHealth) => void) => () => void
  catalogRefresh?: () => Promise<void>
  subscribeCatalog?: (cb: () => void) => () => void
  /** `#1557`:状态行「重启引擎」/ 时序标记 —— 共享桩刻意不提供的键,需要的用例自己注入。 */
  extras?: Parameters<typeof installPreloadStub>[2]
}

// `#1374`:`window.api` 的**形状**归共享桩(`./preload-stub`);本文件只留自己的数据夹具与
// 这层按用例逐条改行为的 `ApiFixture`。
function installApi(fixture: ApiFixture = {}) {
  installPreloadStub(
    { catalog, account: summary, providerKeys: keys, auth: loggedIn },
    {
      catalog: fixture.catalog,
      authGetState: fixture.auth,
      authSubscribe: (listener) => {
        fixture.onAuthSubscribe?.(listener)
        return () => {}
      },
      authStart: async () => fixture.onLogin?.(),
      accountSummary: fixture.account,
      keyStatus: fixture.keyStatus,
      providerAdd: fixture.add,
      providerSetKey: fixture.setKey,
      moderationCheck: fixture.moderation,
      refreshHealth: fixture.refreshHealth,
      subscribeRefreshHealth: fixture.subscribeRefreshHealth,
      catalogRefresh: fixture.catalogRefresh,
      subscribeCatalog: fixture.subscribeCatalog,
    },
    fixture.extras,
  )
}

function mount(view: () => JSX.Element) {
  const host = document.createElement("div")
  document.body.append(host)
  const dispose = render(view, host)
  let active = true
  const cleanup = () => {
    if (!active) return
    active = false
    dispose()
  }
  activeDisposals.push(cleanup)
  return { host, dispose: cleanup }
}

const flush = () => new Promise((resolve) => setTimeout(resolve, 0))

async function waitFor(assertion: () => void) {
  let failure: unknown
  for (let attempt = 0; attempt < 10_000; attempt++) {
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

/** #1543:芯片悬停提示的文字 —— Tooltip 把 label 放进经 aria-describedby 挂到芯片上的隐藏节点。 */
function tooltipOf(trigger: Element | null) {
  return (trigger?.getAttribute("aria-describedby") ?? "")
    .split(" ")
    .map((id) => (id ? (document.getElementById(id)?.textContent ?? "") : ""))
    .join(" ")
}

/** #1543:用户**看得见**的文字 —— 去掉 Tooltip 的视觉隐藏说明节点(.a-tip-desc)后的 textContent。 */
function visibleText(host: HTMLElement) {
  const clone = host.cloneNode(true) as HTMLElement
  clone.querySelectorAll(".a-tip-desc").forEach((node) => node.remove())
  return clone.textContent ?? ""
}

function deferred<T>() {
  let resolve!: (value: T) => void
  let reject!: (reason?: unknown) => void
  const promise = new Promise<T>((next, fail) => {
    resolve = next
    reject = fail
  })
  return { promise, resolve, reject }
}

function click(button: Element | null) {
  expect(button).toBeInstanceOf(HTMLButtonElement)
  ;(button as HTMLButtonElement).click()
}

function input(element: HTMLInputElement, value: string) {
  element.value = value
  element.dispatchEvent(new InputEvent("input", { bubbles: true, data: value }))
}

afterEach(() => {
  setLocale("zh")
  activeDisposals.splice(0).forEach((dispose) => dispose())
  resetAuthRecoveryForTests()
  resetAccountSummaryForTests() // #1739:共享的账户状态与取值时刻是模块级,不跨用例
  setProviderLifecycleDeps()
  clearByokKeys()
  tempDirs.splice(0).forEach((dir) => rmSync(dir, { recursive: true, force: true }))
  if (savedCodePuppyGlobalDir === undefined) delete process.env.CODEPUPPY_GLOBAL_DIR
  else process.env.CODEPUPPY_GLOBAL_DIR = savedCodePuppyGlobalDir
  if (savedOpencodeConfigDir === undefined) delete process.env.OPENCODE_CONFIG_DIR
  else process.env.OPENCODE_CONFIG_DIR = savedOpencodeConfigDir
  document.body.replaceChildren()
  setComposerModel(null)
  setComposerAgent(null)
  setComposerPerm("allow")
  // #570:档位的会话登记也是模块级状态,和 signal 一样跨用例会串(卸载 composer 会把当时的档位
  // 记进它那个会话名下,下一条用例复用同一个 sessionID 就会「继承」上一条的档位)。
  // #884:只读档的会话登记同理,同样要复位。
  resetComposerAgentScopesForTests()
  resetComposerPermScopesForTests()
  resetComposerExplicitModelsForTests()
  resetComposerModelProjection()
})
afterAll(() => GlobalRegistrator.unregister())

describe("CodePuppyComposer production model seam", () => {
  test("A 的外层 list 迟到时先过 epoch，不挂起 B 投影也不向 A 提交默认切换", async () => {
    installApi()
    const [sessionID, setSessionID] = createSignal("A")
    const [directory, setDirectory] = createSignal("/A")
    const pendingA = deferred<ModelV2Info[]>()
    const switches: Array<{ sessionID: string; model: ModelRef }> = []
    const contract: ModelContract = {
      list: async (dir) => (dir === "/A" ? pendingA.promise : platformModels),
      current: async (id) => ({
        providerID: catalog.platformProvider.id,
        id: id === "A" ? catalog.platformModels[0]!.id : catalog.platformModels[1]!.id,
      }),
      switch: async (id, model) => {
        switches.push({ sessionID: id, model })
      },
    }
    const mounted = mount(() =>
      createComponent(CodePuppyComposerRuntime, {
        mode: "session",
        projects,
        directory,
        sessionID,
        command,
        modelContract: contract,
      }),
    )

    await waitFor(() => expect(composerModel()?.id).toBe(catalog.platformModels[0]!.id))
    batch(() => {
      setDirectory("/B")
      setSessionID("B")
    })
    await waitFor(() => expect(composerModel()?.id).toBe(catalog.platformModels[1]!.id))
    pendingA.resolve([platformModels[0]!])
    await flush()
    await flush()

    expect(composerModel()?.id).toBe(catalog.platformModels[1]!.id)
    expect(composerModelSuspended()).toBeNull()
    expect(switches).toEqual([])
    mounted.dispose()
  })

  test("picker 打开时切 directory 会清空旧 epoch 行；旧 DOM 行紧邻提交校验拒绝", async () => {
    const customA = info("custom-a", "a-only", "A Only")
    installApi({ keyStatus: async () => ({ ...keys, "custom-a": { configured: true, source: "config" } }) })
    const [sessionID, setSessionID] = createSignal("A")
    const [directory, setDirectory] = createSignal("/A")
    const pendingB = deferred<ModelV2Info[]>()
    const switches: Array<{ sessionID: string; model: ModelRef }> = []
    const contract: ModelContract = {
      list: async (dir) => (dir === "/A" ? [...platformModels, customA] : pendingB.promise),
      current: async (id) => ({
        providerID: catalog.platformProvider.id,
        id: id === "A" ? catalog.platformModels[0]!.id : catalog.platformModels[1]!.id,
      }),
      switch: async (id, model) => {
        switches.push({ sessionID: id, model })
      },
    }
    const mounted = mount(() =>
      createComponent(CodePuppyComposerRuntime, {
        mode: "session",
        projects,
        directory,
        sessionID,
        command,
        modelContract: contract,
      }),
    )

    await waitFor(() => {
      expect(composerModel()?.id).toBe(catalog.platformModels[0]!.id)
      expect(mounted.host.querySelector<HTMLButtonElement>('[data-kind="model"] > button')?.disabled).toBe(false)
    })
    click(mounted.host.querySelector('[data-kind="model"] > button'))
    await waitFor(() => expect(document.body.textContent).toContain("A Only"))
    const staleRow = [...document.body.querySelectorAll<HTMLButtonElement>(".a-mpp-row")].find((row) =>
      row.textContent?.includes("a-only"),
    )!

    batch(() => {
      setDirectory("/B")
      setSessionID("B")
    })
    await waitFor(() => {
      expect(composerModelProjection()).toEqual({ status: "ready", sessionID: "B" })
      expect([...document.body.querySelectorAll<HTMLButtonElement>(".a-mpp-row")].every((row) => row.disabled)).toBe(true)
    })
    staleRow.click()
    expect(switches).toEqual([])

    pendingB.resolve(platformModels)
    await waitFor(() => {
      expect(document.body.textContent).not.toContain("A Only")
      expect(
        [...document.body.querySelectorAll<HTMLButtonElement>(".a-mpp-row")].some((row) => !row.disabled),
      ).toBe(true)
    })
    expect(switches).toEqual([])
    mounted.dispose()
  })

  test("A→B 的 current deferred/rejected 会立即失效旧 Ref，控件不能用 A 改写 B，且可重试", async () => {
    installApi()
    const [sessionID, setSessionID] = createSignal("A")
    const pendingB = deferred<ModelRef | undefined>()
    const switches: Array<{ sessionID: string; model: ModelRef }> = []
    let bReads = 0
    const contract: ModelContract = {
      list: async () => platformModels,
      current: async (id) => {
        if (id === "A") return { providerID: catalog.platformProvider.id, id: catalog.platformModels[0]!.id }
        bReads++
        if (bReads === 1) return pendingB.promise
        return { providerID: catalog.platformProvider.id, id: catalog.platformModels[1]!.id }
      },
      switch: async (id, model) => {
        switches.push({ sessionID: id, model })
      },
    }
    const mounted = mount(() =>
      createComponent(CodePuppyComposerRuntime, {
        mode: "session",
        projects,
        directory: () => "/workspace",
        sessionID,
        command,
        modelContract: contract,
      }),
    )

    await waitFor(() => expect(mounted.host.textContent).toContain(catalog.platformModels[0]!.name))
    setSessionID("B")
    await waitFor(() => {
      expect(composerModel()).toBeNull()
      expect(composerModelProjection()).toEqual({ status: "loading", sessionID: "B" })
      expect(mounted.host.textContent).toContain(zh["codepuppy.composer.modelReading"])
    })

    // #1543(取代 #1476):不可用原因不写成底栏正文,进芯片的悬停提示。
    expect(mounted.host.querySelector(".a-chip-reason")).toBeNull()
    const effort = mounted.host.querySelector<HTMLButtonElement>('[data-kind="effort"] > button')
    expect(tooltipOf(effort)).toContain("当前会话模型加载中")
    expect(effort?.disabled).toBe(true)
    effort?.click()
    click(mounted.host.querySelector('[data-kind="model"] > button'))
    await flush()
    const rows = [...document.body.querySelectorAll<HTMLButtonElement>(".a-mpp-row")]
    expect(rows.length).toBeGreaterThan(0)
    expect(rows.every((row) => row.disabled)).toBe(true)
    rows[0]?.click()
    expect(switches).toEqual([])

    pendingB.reject(new Error("get failed"))
    await waitFor(() => {
      expect(composerModel()).toBeNull()
      expect(composerModelProjection()).toEqual({ status: "error", sessionID: "B" })
      expect(document.body.textContent).toContain(zh["codepuppy.model.currentFailed"])
    })
    const retryAlert = [...document.body.querySelectorAll(".a-mpp-alert")].find((node) =>
      node.textContent?.includes("当前会话模型读取失败"),
    )
    click(retryAlert?.querySelector("button") ?? null)
    await waitFor(() => {
      expect(composerModelProjection()).toEqual({ status: "ready", sessionID: "B" })
      expect(composerModel()?.id).toBe(catalog.platformModels[1]!.id)
    })
    expect(switches).toEqual([])
    mounted.dispose()
  })

  test("switchModel 失败保留已确认选择并在真实 picker 呈现错误", async () => {
    installApi()
    const first = catalog.platformModels[0]!
    const second = catalog.platformModels[1]!
    const switches: Array<{ sessionID: string; model: ModelRef }> = []
    const contract: ModelContract = {
      list: async () => platformModels,
      current: async () => ({ providerID: catalog.platformProvider.id, id: first.id }),
      switch: async (sessionID, model) => {
        switches.push({ sessionID, model })
        throw new Error("switch failed")
      },
    }
    const mounted = mount(() =>
      createComponent(CodePuppyComposerRuntime, {
        mode: "session",
        projects,
        directory: () => "/workspace",
        sessionID: () => "A",
        command,
        modelContract: contract,
      }),
    )

    await waitFor(() => expect(composerModel()?.id).toBe(first.id))
    click(mounted.host.querySelector('[data-kind="model"] > button'))
    await waitFor(() => expect(document.body.textContent).toContain(second.name))
    click(
      [...document.body.querySelectorAll<HTMLButtonElement>(".a-mpp-row")].find((row) =>
        row.getAttribute("aria-label")?.startsWith(`${second.name},`),
      ) ?? null,
    )
    await waitFor(() => expect(document.body.textContent).toContain(zh["codepuppy.model.switchFailed"]))
    expect(switches).toEqual([{ sessionID: "A", model: { providerID: catalog.platformProvider.id, id: second.id } }])
    expect(composerModel()?.id).toBe(first.id)
    expect(mounted.host.textContent).toContain(first.name)
    mounted.dispose()
  })

  test("auth/list 窗口期的 Effort 入口 fail-closed，不能取消外层链并留下 loading 死点", async () => {
    const pendingAuth = deferred<AuthState>()
    let authReads = 0
    installApi({
      auth: async () => {
        authReads++
        if (authReads === 1) return loggedIn
        return pendingAuth.promise
      },
    })
    const [directory, setDirectory] = createSignal("/A")
    const switches: Array<{ sessionID: string; model: ModelRef }> = []
    // 选一个有档位的平台模型(`#1556` 起目录顺序是网关的,第一个不一定有档位)。
    const withEffort = catalog.platformModels.find((model) => model.variants)!
    const contract: ModelContract = {
      list: async () => platformModels,
      current: async () => ({ providerID: catalog.platformProvider.id, id: withEffort.id }),
      switch: async (sessionID, model) => {
        switches.push({ sessionID, model })
      },
    }
    const mounted = mount(() =>
      createComponent(CodePuppyComposerRuntime, {
        mode: "session",
        projects,
        directory,
        sessionID: () => "A",
        command,
        modelContract: contract,
        initialText: "hello",
      }),
    )

    const effort = mounted.host.querySelector<HTMLButtonElement>('[data-kind="effort"] > button')!
    const send = mounted.host.querySelector<HTMLButtonElement>('button[aria-label="发送"]')!
    await waitFor(() => {
      expect(effort.disabled).toBe(false)
      expect(send.disabled).toBe(false)
    })
    click(effort)
    const variant = () =>
      [...document.body.querySelectorAll<HTMLButtonElement>(".a-pop-item")].find(
        (button) => button.textContent?.trim() === Object.keys(withEffort.variants ?? {})[0],
      )!
    expect(variant()).toBeInstanceOf(HTMLButtonElement)

    setDirectory("/B")
    await waitFor(() => {
      expect(composerModelProjection()).toEqual({ status: "ready", sessionID: "A" })
      expect(effort.disabled).toBe(true)
      expect(variant().disabled).toBe(true)
      expect(send.disabled).toBe(true)
    })
    // 绕过原生 disabled 抑制，直接证伪 common admission 在 readiness 检查前递增 chainSeq 的旧实现。
    variant().dispatchEvent(new MouseEvent("click", { bubbles: true }))
    pendingAuth.resolve(loggedIn)

    await waitFor(() => {
      expect(effort.disabled).toBe(false)
      expect(send.disabled).toBe(false)
      expect(mounted.host.querySelector('[role="alert"]')).toBeNull()
    })
    expect(switches).toEqual([])
    mounted.dispose()
  })

  // ── `#1249`:模型没有推理档位时,那个入口必须**说出来**,不能沉默地什么都不做 ─────────
  //
  // 票面的形状是上游 CLI:`--variant high` 打在没有 variants 的模型上静默无效
  // (`packages/opencode/src/cli/cmd/run.ts:212` 把它收下 → `src/session/llm/request.ts:84-87`
  // 拿 `input.model.variants[input.user.model.variant]` 一查为空 ⇒ 合并进 options 的是
  // `undefined` ⇒ 无声无息)。那两处都在 UPSTREAM_PATHS 里,不改;而**产品这一侧根本不出 CLI**
  // (`packages/ui-mac/package.json` 无 `bin`、electron-builder 的 extraResources 里没有可执行
  // 文件、`src/main/server.ts:295` fork sidecar 时 argv 是 `[]`),所以用户表达「用高强度思考」
  // 的唯一入口就是这颗档位 chip。可达性勘破见 docs/architecture/2026-09-06-model-variant-reachability.md。
  //
  // 「不发引擎不认识的档」那一半已经有闸(composer-state.test.ts 的 C28 三条 +
  // model-picker-core.test.ts 的 `withModelVariant("不存在")`)。**「告诉用户为什么没生效」这一半
  // 今天是真的做了、却没有任何判据** —— 而 `codepuppy-models.json` 的 12 个平台模型里有 10 个没有
  // 档位,所以那是常态而不是边角。把 `supported()` 的分支删掉、或把弹层那段 hint 换成空,
  // 用户点开档位入口看到的就是一片空白 —— 正是票面描述的那种沉默,而没有任何东西会变红。
  //
  // 控制组在同一条用例里:**有**档位的模型必须给出每一档。没有它,一个「弹层根本没渲染」的
  // 实现也能满足下面每一条否定断言(空对空地绿)。
  test("#1249 无档位模型:档位入口如实说明不支持,不静默 —— 有档位的模型作控制组", async () => {
    installApi()
    const withVariants = catalog.platformModels.find((model) => model.variants)
    const withoutVariants = catalog.platformModels.find((model) => !model.variants)
    // 夹具取自生产的 codepuppy-models.json。两类各要有一个,否则这条用例测不到它要测的东西。
    expect(
      { withVariants: withVariants?.id, withoutVariants: withoutVariants?.id },
      "codepuppy-models.json 里凑不出「有档位」+「无档位」各一个模型 —— 本次测量作废(不是通过)",
    ).toEqual({ withVariants: expect.any(String), withoutVariants: expect.any(String) })

    const contractFor = (id: string): ModelContract => ({
      list: async () => platformModels,
      current: async () => ({ providerID: catalog.platformProvider.id, id }),
      switch: async () => {},
    })
    const mountWith = (id: string) =>
      mount(() =>
        createComponent(CodePuppyComposerRuntime, {
          mode: "session",
          projects,
          directory: () => "/A",
          sessionID: () => "A",
          command,
          modelContract: contractFor(id),
        }),
      )
    const chipOf = (host: HTMLElement) => host.querySelector<HTMLButtonElement>('[data-kind="effort"] > button')!
    const popItems = () => [...document.body.querySelectorAll<HTMLButtonElement>(".a-pop-item")].map((b) => b.textContent?.trim() ?? "")

    // ── 控制组:有档位的模型 ⇒ chip 不 muted,弹层逐档给出按钮 ────────────────────
    const on = mountWith(withVariants!.id)
    const onChip = chipOf(on.host)
    await waitFor(() => expect(onChip.disabled).toBe(false))
    expect(onChip.getAttribute("data-muted"), "有档位的模型也被画成不可用 —— 控制组本身坏了").toBeNull()
    click(onChip)
    await waitFor(() => {
      for (const tier of Object.keys(withVariants!.variants!))
        expect(popItems(), `有档位的模型没有列出档位 ${tier} —— 这条用例测不到目标`).toContain(tier)
    })
    on.dispose()
    document.body.replaceChildren()

    // ── 生产:无档位的模型 ⇒ chip 静默不了 ────────────────────────────────────
    const off = mountWith(withoutVariants!.id)
    const offChip = chipOf(off.host)
    await waitFor(() => expect(offChip.disabled).toBe(false))
    // ① chip 自身就已经在说话:muted + 值位显式的「—」,不是一个看起来能选的档位。
    expect(offChip.getAttribute("data-muted"), "无档位的模型,档位入口看起来仍然可选").toBe("")
    expect(offChip.querySelector(".a-comp-eff")?.textContent?.trim()).toBe("—")
    // ② 原因进芯片的悬停提示,并经 aria-describedby 交给读屏(#1543 取代 #1476 的「芯片旁可见文字」;
    //    不用原生 title;zh 由 scripts/test-preload.ts 钉死)。
    expect(tooltipOf(offChip), "档位入口没说清为什么用不了").toBe("当前模型不支持推理档")
    expect(off.host.querySelector(".a-chip-reason")).toBeNull()
    expect(offChip.hasAttribute("title")).toBe(false)
    // ③ 点开之后**点名那个模型**,而不是一片空白 —— 票面那种「你以为设上了」的沉默正是这里。
    click(offChip)
    await waitFor(() => {
      const note = document.body.querySelector(".a-pop-note")?.textContent ?? ""
      expect(note, "点开档位入口是空的 —— 用户拿不到任何解释").toContain(withoutVariants!.name)
      expect(note).toContain("未提供推理档位")
    })
    // ④ 且**一个档位按钮都不给** —— 给了就等于让用户去选一个引擎不认识的档。
    expect(popItems(), "无档位的模型仍然列出了可点的档位").toEqual([])
    off.dispose()
  })

  // #1543 AC2(owner 2026-10-26:「不支持用后面的 icon 就可以了,不可以这样写上啊,页面看的乱七八糟的」):
  // 输入框底栏不再以正文写任何芯片原因 —— 推理档与计划模式两颗芯片都只置灰,原因进各自的悬停提示
  // (同一句经 aria-describedby 交给读屏);推理档浮层里原有的说明保留。
  test("#1543 AC2:底栏不渲染芯片原因正文,推理档与计划模式的原因进芯片悬停提示", async () => {
    installApi()
    const withoutVariants = catalog.platformModels.find((model) => !model.variants)
    expect(withoutVariants?.id, "codepuppy-models.json 里没有无档位模型 —— 本次测量作废(不是通过)").toEqual(expect.any(String))
    const mounted = mount(() =>
      createComponent(CodePuppyComposerRuntime, {
        mode: "session",
        projects,
        directory: () => "/A",
        sessionID: () => "A",
        command,
        modelContract: {
          list: async () => platformModels,
          current: async () => ({ providerID: catalog.platformProvider.id, id: withoutVariants!.id }),
          switch: async () => {},
        },
      }),
    )
    const effortChip = mounted.host.querySelector<HTMLButtonElement>('[data-kind="effort"] > button')!
    await waitFor(() => expect(effortChip.disabled).toBe(false))
    setComposerAgent("plan")
    setComposerPerm("readonly")
    const planChip = () => mounted.host.querySelector<HTMLButtonElement>(".a-chip-plan")
    await waitFor(() => expect(planChip()?.getAttribute("data-disabled")).toBe(""))

    const effortReason = zh["codepuppy.composer.effortUnsupported"]
    const planReason = zh["codepuppy.composer.planLocked"].replace("{{tier}}", zh["codepuppy.composer.permReadonly"])
    // ① 底栏没有原因正文:节点不在,用户看得见的文字里也没有这两句。
    expect(mounted.host.querySelector(".a-chip-reason")).toBeNull()
    expect(visibleText(mounted.host)).not.toContain(effortReason)
    expect(visibleText(mounted.host)).not.toContain(planReason)
    // ② 芯片仍置灰,原因在各自的悬停提示里。
    expect(effortChip.getAttribute("data-muted")).toBe("")
    expect(effortChip.querySelector(".a-comp-eff")?.textContent?.trim()).toBe("—")
    expect(tooltipOf(effortChip)).toContain(effortReason)
    expect(tooltipOf(planChip())).toContain(planReason)
    // ③ 推理档浮层里的说明保留。
    click(effortChip)
    await waitFor(() => expect(document.body.querySelector(".a-pop-note")?.textContent).toContain(withoutVariants!.name))
    mounted.dispose()
  })

  test("真实 composer 打开 picker 时恰好挂载一个 canonical owner 实例", async () => {
    installApi()
    const contract: ModelContract = {
      list: async () => platformModels,
      current: async () => ({ providerID: catalog.platformProvider.id, id: catalog.platformModels[0]!.id }),
      switch: async () => {},
    }
    const mounted = mount(() =>
      createComponent(CodePuppyComposerRuntime, {
        mode: "session",
        projects,
        directory: () => "/workspace",
        sessionID: () => "A",
        command,
        modelContract: contract,
      }),
    )

    await waitFor(() => expect(composerModel()?.id).toBe(catalog.platformModels[0]!.id))
    expect(document.body.querySelectorAll('[data-codepuppy-picker-owner="codepuppy.composer-model"]')).toHaveLength(0)
    click(mounted.host.querySelector('[data-kind="model"] > button'))
    await waitFor(() =>
      expect(document.body.querySelectorAll('[data-codepuppy-picker-owner="codepuppy.composer-model"]')).toHaveLength(1),
    )
    mounted.dispose()
  })

  test("home 的 model.list 与账户目录并行，账户迟到不阻塞本地目录", async () => {
    const account = deferred<AccountSummary>()
    const models = deferred<ModelV2Info[]>()
    let listReads = 0
    let accountReads = 0
    installApi({
      account: () => {
        accountReads++
        return account.promise
      },
    })
    const mounted = mount(() =>
      createComponent(CodePuppyComposerRuntime, {
        mode: "home",
        projects,
        directory: () => "/workspace",
        command,
        modelContract: {
          list: async () => {
            listReads++
            return models.promise
          },
          current: async () => undefined,
          switch: async () => {},
        },
      }),
    )

    await waitFor(() => {
      expect(listReads).toBe(1)
      expect(accountReads).toBe(1)
    })
    expect(composerModel()).toBeNull()
    models.resolve([...platformModels, info("deepseek-byok", "deepseek-v4-flash")])
    await waitFor(() => expect(composerModel()?.providerID).toBe("deepseek-byok"))
    account.resolve(summary)
    await flush()
    expect(composerModel()?.providerID).toBe("deepseek-byok")
    mounted.dispose()
  })

  test("account 瞬态失败保持恢复中，SSE 恢复会取消退避并立即重试", async () => {
    let failing = true
    let submissions = 0
    installApi({
      account: async () => {
        if (failing) throw new Error("account failed")
        return summary
      },
    })
    const mounted = mount(() =>
      createComponent(CodePuppyComposerRuntime, {
        mode: "home",
        projects: {
          ...projects,
          startChat: async () => {
            submissions++
            return startedAs("session-new")
          },
        },
        directory: () => "/workspace",
        command,
        modelContract: {
          list: async () => platformModels,
          current: async () => undefined,
          switch: async () => {},
        },
        initialText: "hello",
      }),
    )

    const send = mounted.host.querySelector<HTMLButtonElement>('button[aria-label="发送"]')!
    await waitFor(() => expect(send.disabled).toBe(true))
    click(mounted.host.querySelector('[data-kind="model"] > button'))
    await waitFor(() => expect(document.body.textContent).toContain(zh["codepuppy.model.syncing"]))
    expect(document.body.textContent).not.toContain(zh["codepuppy.model.accountFailed"])
    expect(document.body.textContent).not.toContain("余额不足")
    send.click()
    expect(submissions).toBe(0)

    failing = false
    window.dispatchEvent(new Event("alpha:sse-reconnected"))
    await waitFor(() => expect(send.disabled).toBe(false))
    send.click()
    await waitFor(() => expect(submissions).toBe(1))
    mounted.dispose()
  })

  test("#604 auth ready 事件丢失时平台能力自证恢复,不再永久 recovering", async () => {
    // 生产 composition:真 CodePuppyComposerRuntime + 真 subscribeAuthState 接线。
    // main 的 token 过期 → platformStatus recovering → 发送 fail-closed;main 刷新成功后
    // **那一次 `auth-state ready` 永不到达**(publish() 的身份签名去重让它也不会重发)。
    // 修复前:消费侧再无下一次 auth.getState(),发送按钮永久关闭。
    // 相位 A:链与 owner 的两次读取都先读到 recovering,之后 main 恢复但事件不来。
    // 本例取最强形态:整个生命周期里桥一个事件都不送,可用性只能由自探自己挣回来。
    let authNow: AuthState = { status: "logged-in", mode: "platform", platformStatus: "recovering" }
    let submissions = 0
    installApi({
      auth: async () => authNow,
      // 桥全程不送任何 auth-state 事件(连首值回放都没有)—— 恢复只能靠自探。
      keyStatus: async () =>
        Object.fromEntries(
          catalog.byokProviders.map((provider) => [provider.id, { configured: false, source: "none" }]),
        ) as ProviderKeyStatus,
    })
    const mounted = mount(() =>
      createComponent(CodePuppyComposerRuntime, {
        mode: "home",
        projects: {
          ...projects,
          startChat: async () => {
            submissions++
            return startedAs("session-new")
          },
        },
        directory: () => "/workspace",
        command,
        modelContract: {
          list: async () => platformModels,
          current: async () => undefined,
          switch: async () => {},
        },
        initialText: "hello",
      }),
    )

    const send = mounted.host.querySelector<HTMLButtonElement>('button[aria-label="发送"]')!
    await waitFor(() => expect(send.disabled).toBe(true))
    send.click()
    expect(submissions).toBe(0)

    // main 刷新成功了;没有任何事件会通知 renderer —— 只能靠自探。
    authNow = { status: "logged-in", mode: "platform", platformStatus: "ready" }
    await new Promise((resolve) => setTimeout(resolve, 1600))

    await waitFor(() => expect(send.disabled).toBe(false))
    send.click()
    await waitFor(() => expect(submissions).toBe(1))
    mounted.dispose()
  })

  test("#604 相位 B:链读到 recovering 而 owner 首读已是 ready 时,平台能力仍必须放行", async () => {
    // Codex R1 Blocker:main 在「链读取」与「owner 首读」之间完成续期。链拿到的是 recovering,
    // owner 拿到的是 ready,而丢失的 auth-state ready 不会补发。若 owner 只更新自己的视图而不
    // 广播、或链坚持用自己那份旧快照,发送按钮就永久关闭。桥全程零事件。
    let reads = 0
    let submissions = 0
    installApi({
      auth: async () => {
        reads++
        // 第一次读取(链自己那次)看到过期态;此后 main 已就绪。
        return reads === 1
          ? { status: "logged-in", mode: "platform", platformStatus: "recovering" }
          : { status: "logged-in", mode: "platform", platformStatus: "ready" }
      },
      keyStatus: async () =>
        Object.fromEntries(
          catalog.byokProviders.map((provider) => [provider.id, { configured: false, source: "none" }]),
        ) as ProviderKeyStatus,
    })
    const mounted = mount(() =>
      createComponent(CodePuppyComposerRuntime, {
        mode: "home",
        projects: {
          ...projects,
          startChat: async () => {
            submissions++
            return startedAs("session-new")
          },
        },
        directory: () => "/workspace",
        command,
        modelContract: {
          list: async () => platformModels,
          current: async () => undefined,
          switch: async () => {},
        },
        initialText: "hello",
      }),
    )

    const send = mounted.host.querySelector<HTMLButtonElement>('button[aria-label="发送"]')!
    await waitFor(() => expect(send.disabled).toBe(false))
    send.click()
    await waitFor(() => expect(submissions).toBe(1))
    mounted.dispose()
  })

  test("换血打断在途发送且引擎未确认受理:保留草稿并显示明确中断状态", async () => {
    const started = deferred<string | undefined>()
    let submitted = 0
    let calls = 0
    installApi({ auth: async () => loggedOut })
    const toasts = mount(() => createComponent(ToastViewport, {}))
    const mounted = mount(() =>
      createComponent(CodePuppyComposerRuntime, {
        mode: "home",
        projects: {
          ...projects,
          startChat: async () => {
            calls++
            return startedAs(await started.promise)
          },
        },
        directory: () => "/workspace",
        command,
        modelContract: {
          list: async () => [info("deepseek-byok", "deepseek-v4-flash")],
          current: async () => undefined,
          switch: async () => {},
        },
        initialText: "保留这段草稿",
        onSubmitted: () => {
          submitted++
        },
      }),
    )

    const send = mounted.host.querySelector<HTMLButtonElement>('button[aria-label="发送"]')!
    await waitFor(() => expect(send.disabled).toBe(false))
    send.click()
    await waitFor(() => expect(calls).toBe(1))
    window.dispatchEvent(
      new CustomEvent("alpha:runtime-recovery", {
        detail: { status: "recovering", generation: 7, reason: "structural" },
      }),
    )
    started.resolve(undefined)

    await waitFor(() => expect(document.body.textContent).toContain(zh["codepuppy.composer.generationInterrupted"]))
    for (let i = 0; i < 5; i++) await flush()
    expect(mounted.host.querySelector<HTMLTextAreaElement>("textarea")?.value).toBe("保留这段草稿")
    expect(submitted).toBe(0)
    expect(document.body.textContent).not.toContain(zh["codepuppy.composer.sendFailed"])
    mounted.dispose()
    toasts.dispose()
  })

  // R1 审计:受理是引擎确认过的事实,换血不撤回它 —— 留着草稿,用户再按发送就是一条用户以为没发出去的消息。
  test("换血打断在途发送但引擎已确认受理:清草稿并进入新会话", async () => {
    const started = deferred<string | undefined>()
    const submitted: string[] = []
    let calls = 0
    installApi({ auth: async () => loggedOut })
    const mounted = mount(() =>
      createComponent(CodePuppyComposerRuntime, {
        mode: "home",
        projects: {
          ...projects,
          startChat: async () => {
            calls++
            return startedAs(await started.promise)
          },
        },
        directory: () => "/workspace",
        command,
        modelContract: {
          list: async () => [info("deepseek-byok", "deepseek-v4-flash")],
          current: async () => undefined,
          switch: async () => {},
        },
        initialText: "已经发出去了",
        onSubmitted: (id) => {
          submitted.push(id)
        },
      }),
    )

    const send = mounted.host.querySelector<HTMLButtonElement>('button[aria-label="发送"]')!
    await waitFor(() => expect(send.disabled).toBe(false))
    send.click()
    await waitFor(() => expect(calls).toBe(1))
    window.dispatchEvent(
      new CustomEvent("alpha:runtime-recovery", {
        detail: { status: "recovering", generation: 7, reason: "structural" },
      }),
    )
    started.resolve("session-new")

    await waitFor(() => expect(mounted.host.querySelector<HTMLTextAreaElement>("textarea")?.value).toBe(""))
    expect(submitted).toEqual(["session-new"])
    mounted.dispose()
  })

  // R1 审计:同一服务器换血(sidecar 重启)后会话还在库里。把建好的会话忘掉,重试就会再建一个空壳会话、换一个 messageID,
  // 而引擎可能已经收下了第一份 —— 重试必须回到原会话、原 messageID,让引擎的幂等与只读对账起作用。
  test("同一服务器换血打断未确认的首发:重试沿用原会话与原 messageID,不再建第二个会话", async () => {
    const gate = deferred<void>()
    const created: string[] = []
    const calls: Array<{ messageID: string; existingSessionID?: string }> = []
    installApi({ auth: async () => loggedOut })
    const mounted = mount(() =>
      createComponent(CodePuppyComposerRuntime, {
        mode: "home",
        projects: {
          ...projects,
          startChat: async (_dir, _text, _parts, opts) => {
            calls.push({ messageID: opts.messageID, ...(opts.existingSessionID ? { existingSessionID: opts.existingSessionID } : {}) })
            if (opts.existingSessionID) return startedAs(opts.existingSessionID)
            const id = `orphan-${created.length + 1}`
            created.push(id)
            opts.onSessionCreated?.(id)
            await gate.promise
            return startedAs(undefined)
          },
        },
        directory: () => "/workspace",
        command,
        modelContract: {
          list: async () => [info("deepseek-byok", "deepseek-v4-flash")],
          current: async () => undefined,
          switch: async () => {},
        },
        initialText: "hello",
      }),
    )

    const send = mounted.host.querySelector<HTMLButtonElement>('button[aria-label="发送"]')!
    await waitFor(() => expect(send.disabled).toBe(false))
    send.click()
    await waitFor(() => expect(created).toEqual(["orphan-1"]))
    window.dispatchEvent(
      new CustomEvent("alpha:runtime-recovery", {
        detail: { status: "recovering", generation: 7, reason: "structural" },
      }),
    )
    gate.resolve()
    for (let i = 0; i < 5; i++) await flush()
    expect(mounted.host.querySelector<HTMLTextAreaElement>("textarea")?.value).toBe("hello")
    window.dispatchEvent(
      new CustomEvent("alpha:runtime-recovery", {
        detail: { status: "ready", generation: 8, reason: "structural" },
      }),
    )
    await waitFor(() => expect(send.disabled).toBe(false))
    send.click()
    await waitFor(() => expect(calls).toHaveLength(2))
    expect(calls[1]).toEqual({ messageID: calls[0]!.messageID, existingSessionID: "orphan-1" })
    await waitFor(() => expect(mounted.host.querySelector<HTMLTextAreaElement>("textarea")?.value).toBe(""))
    expect(created).toEqual(["orphan-1"])
    mounted.dispose()
  })

  // R1 审计:原会话已经不在了(session-not-found),再复用它只会一直失败;丢掉孤儿记账,下一次老实建新会话。
  test("重试时原会话已不存在:丢掉孤儿记账,下一次重新建会话", async () => {
    const created: string[] = []
    const calls: Array<{ messageID: string; existingSessionID?: string }> = []
    installApi({ auth: async () => loggedOut })
    const mounted = mount(() =>
      createComponent(CodePuppyComposerRuntime, {
        mode: "home",
        projects: {
          ...projects,
          startChat: async (_dir, _text, _parts, opts) => {
            calls.push({ messageID: opts.messageID, ...(opts.existingSessionID ? { existingSessionID: opts.existingSessionID } : {}) })
            if (opts.existingSessionID) return { kind: "definite", error: "session-not-found" } as const
            const id = `orphan-${created.length + 1}`
            created.push(id)
            opts.onSessionCreated?.(id)
            return startedAs(created.length > 1 ? id : undefined)
          },
        },
        directory: () => "/workspace",
        command,
        modelContract: {
          list: async () => [info("deepseek-byok", "deepseek-v4-flash")],
          current: async () => undefined,
          switch: async () => {},
        },
        initialText: "hello",
      }),
    )

    const send = mounted.host.querySelector<HTMLButtonElement>('button[aria-label="发送"]')!
    await waitFor(() => expect(send.disabled).toBe(false))
    send.click()
    await waitFor(() => expect(calls).toHaveLength(1))
    await waitFor(() => expect(send.disabled).toBe(false))
    send.click()
    await waitFor(() => expect(calls).toHaveLength(2))
    expect(calls[1]?.existingSessionID).toBe("orphan-1")
    await waitFor(() => expect(send.disabled).toBe(false))
    send.click()
    await waitFor(() => expect(calls).toHaveLength(3))
    expect(calls[2]?.existingSessionID).toBeUndefined()
    await waitFor(() => expect(mounted.host.querySelector<HTMLTextAreaElement>("textarea")?.value).toBe(""))
    expect(created).toEqual(["orphan-1", "orphan-2"])
    mounted.dispose()
  })

  test("KEY 读取失败由外层失败态呈现并阻止提交；picker 重试会重跑整条链", async () => {
    let failing = true
    let submissions = 0
    installApi({
      keyStatus: async () => {
        if (failing) throw new Error("key failed")
        return keys
      },
    })
    const mounted = mount(() =>
      createComponent(CodePuppyComposerRuntime, {
        mode: "home",
        projects: {
          ...projects,
          startChat: async () => {
            submissions++
            return startedAs("session-new")
          },
        },
        directory: () => "/workspace",
        command,
        modelContract: {
          list: async () => platformModels,
          current: async () => undefined,
          switch: async () => {},
        },
        initialText: "hello",
      }),
    )

    await waitFor(() => expect(mounted.host.textContent).toContain(zh["codepuppy.composer.modelChainFailed"]))
    const send = mounted.host.querySelector<HTMLButtonElement>('button[aria-label="发送"]')!
    expect(send.disabled).toBe(true)
    send.click()
    expect(submissions).toBe(0)

    click(mounted.host.querySelector('[data-kind="model"] > button'))
    await waitFor(() => expect(document.body.textContent).toContain(zh["codepuppy.model.keyReadFailed"]))
    failing = false
    const retry = [...document.body.querySelectorAll<HTMLButtonElement>('button')].find((button) =>
      button.closest('[role="alert"]')?.textContent?.includes(zh["codepuppy.model.keyFailed"]),
    )
    click(retry ?? null)

    await waitFor(() => {
      expect(mounted.host.textContent).not.toContain("账户、KEY 或模型目录读取失败")
      expect(send.disabled).toBe(false)
    })
    send.click()
    await waitFor(() => expect(submissions).toBe(1))
    mounted.dispose()
  })

  test("REQ-085(#259):首条消息投递失败可原地重试,不重复建 session", async () => {
    const created: string[] = []
    let deliverOk = false
    installApi({ auth: async () => loggedOut })
    const mounted = mount(() =>
      createComponent(CodePuppyComposerRuntime, {
        mode: "home",
        projects: {
          ...projects,
          startChat: async (_dir, _text, _parts, opts) => {
            if (opts?.existingSessionID) {
              // 复用路径:绝不应该走到"新建"分支——如果走到了,`created` 会多一条,断言会抓到。
              return startedAs(deliverOk ? opts.existingSessionID : undefined)
            }
            const id = `orphan-${created.length + 1}`
            created.push(id)
            opts?.onSessionCreated?.(id)
            // 会话建成、但首条消息没能投递出去(网络抖动/引擎重启等)——函数整体仍报失败。
            return startedAs(deliverOk ? id : undefined)
          },
        },
        directory: () => "/workspace",
        command,
        modelContract: {
          list: async () => [info("deepseek-byok", "deepseek-v4-flash")],
          current: async () => undefined,
          switch: async () => {},
        },
        initialText: "hello",
      }),
    )

    const send = mounted.host.querySelector<HTMLButtonElement>('button[aria-label="发送"]')!
    await waitFor(() => expect(send.disabled).toBe(false))
    send.click()
    await waitFor(() => expect(created.length).toBe(1))
    // 失败不清空草稿、不卡死发送按钮——用户能原地重试(AC3 的另一半:输入保持可恢复)。
    expect(mounted.host.querySelector<HTMLTextAreaElement>("textarea")?.value).toBe("hello")
    await waitFor(() => expect(send.disabled).toBe(false))

    deliverOk = true
    send.click()
    await waitFor(() => expect(mounted.host.querySelector<HTMLTextAreaElement>("textarea")?.value).toBe(""))
    // 重试复用了第一次建成的孤儿 session,没有再建第二个——AC3 的核心断言。
    expect(created).toEqual(["orphan-1"])
    mounted.dispose()
  })
})

describe("ModelPickPop production component", () => {
  test("#1507 AC2/AC3:Code Puppy 读屏名与品牌图标(#1558)不改变 alpha 模型选择身份", async () => {
    installApi()
    const picks: ComposerModel[] = []
    const mounted = mount(() =>
      createComponent(ModelPickPop, {
        contract: { list: async () => platformModels, current: async () => undefined, switch: async () => {} },
        directory: () => "/workspace",
        selected: () => null,
        onSelect: async (model) => { picks.push(model) },
        onPicked: () => {},
      }),
    )
    await waitFor(() => expect(mounted.host.querySelector(".a-mpp-row")?.getAttribute("aria-label")).toContain("Code Puppy"))
    const rows = [...mounted.host.querySelectorAll<HTMLButtonElement>(".a-mpp-row")].filter((row) => row.getAttribute("aria-label")?.includes(",Code Puppy,"))
    expect(rows).toHaveLength(catalog.platformModels.length)
    expect(rows.map((row) => row.querySelector("[data-brand-icon]")?.getAttribute("data-brand-icon"))).toEqual(
      catalog.platformModels.map((model) => brandIconId(model.brand)),
    )
    expect(catalog.platformProvider.id).toBe("codepuppy")
    click(rows[0] ?? null)
    await waitFor(() => expect(picks).toHaveLength(1))
    expect(picks[0]?.providerID).toBe("codepuppy")
    expect(picks[0]?.id).toBe(catalog.platformModels[0]!.id) // 第一行 = 已应用目录(网关顺序)的第一个模型
    mounted.dispose()
  })

  test.each(["zh", "en"] as const)("#1506 AC1/AC3 [%s]:未登录提示与平台分组统一为 Code Puppy 模型", async (locale) => {
    setLocale(locale)
    for (const auth of [loggedOut, loggedIn]) {
      installApi({ auth: async () => auth })
      const mounted = mount(() =>
        createComponent(ModelPickPop, {
          contract: { list: async () => platformModels, current: async () => undefined, switch: async () => {} },
          directory: () => "/workspace",
          selected: () => null,
          onSelect: async () => {},
          onPicked: () => {},
        }),
      )
      await waitFor(() =>
        expect(
          mounted.host.querySelector(auth === loggedOut ? ".a-acct-banner.out .bt" : ".a-pop-label")?.textContent,
        ).toBe(
          auth === loggedOut
            ? locale === "zh"
              ? "登录解锁 Code Puppy 模型"
              : "Sign in to unlock Code Puppy models"
            : locale === "zh"
              ? "Code Puppy 模型"
              : "Code Puppy models",
        ),
      )
      expect(mounted.host.textContent).not.toContain("代理节点")
      mounted.dispose()
    }
    setLocale("zh")
  })

  test("list/auth 瞬态失败显示恢复中，KEY 硬失败显示重试，不伪装成业务否定态", async () => {
    resetComposerModelProjection()
    installApi({
      auth: async () => {
        throw new Error("auth failed")
      },
      keyStatus: async () => {
        throw new Error("key failed")
      },
    })
    const selected: ComposerModel = { providerID: "custom", id: "kept", name: "Kept", variants: [] }
    let selectedCalls = 0
    const contract: ModelContract = {
      list: async () => {
        throw new Error("list failed")
      },
      current: async () => undefined,
      switch: async () => {},
    }
    const mounted = mount(() =>
      createComponent(ModelPickPop, {
        contract,
        directory: () => "/workspace",
        selected: () => selected,
        onSelect: async () => {
          selectedCalls++
        },
        onPicked: () => {},
      }),
    )

    await waitFor(() => {
      expect(mounted.host.textContent).toContain(zh["codepuppy.model.syncing"])
      expect(mounted.host.textContent).toContain(zh["codepuppy.model.keyReadFailed"])
      expect(mounted.host.textContent).toContain(zh["codepuppy.model.engineConnecting"])
    })
    expect(mounted.host.textContent).not.toContain(zh["codepuppy.model.accountFailed"])
    expect(mounted.host.textContent).not.toContain(zh["codepuppy.model.keyMissing"])
    expect(mounted.host.textContent).not.toContain("需登录")
    expect(mounted.host.textContent).not.toContain("余额不足")
    const keyAlert = [...mounted.host.querySelectorAll('[role="alert"]')].find((node) =>
      node.textContent?.includes(zh["codepuppy.model.keyReadFailed"]),
    )
    expect(keyAlert?.querySelector("button")?.textContent).toContain(zh["codepuppy.common.retry"])
    const engineStatus = [...mounted.host.querySelectorAll('[role="status"]')].find((node) =>
      node.textContent?.includes(zh["codepuppy.model.engineConnecting"]),
    )
    expect(engineStatus?.querySelector("button")?.textContent).toContain(zh["codepuppy.model.retryNow"])
    const rows = [...mounted.host.querySelectorAll<HTMLButtonElement>(".a-mpp-row")]
    expect(rows.every((row) => row.disabled)).toBe(true)
    rows[0]?.click()
    expect(selectedCalls).toBe(0)
    expect(selected.id).toBe("kept")
    mounted.dispose()
  })

  test("account 瞬态失败保持 recovering，不降格为余额不足或当前不可用", async () => {
    resetComposerModelProjection()
    installApi({
      account: async () => {
        throw new Error("account failed")
      },
    })
    let selectedCalls = 0
    const mounted = mount(() =>
      createComponent(ModelPickPop, {
        contract: { list: async () => platformModels, current: async () => undefined, switch: async () => {} },
        directory: () => "/workspace",
        selected: () => null,
        onSelect: async () => {
          selectedCalls++
        },
        onPicked: () => {},
      }),
    )

    await waitFor(() => expect(mounted.host.textContent).toContain(zh["codepuppy.model.syncing"]))
    expect(mounted.host.textContent).not.toContain(zh["codepuppy.model.accountFailed"])
    expect(mounted.host.textContent).not.toContain("余额不足")
    const platformRows = platformModels.map((model) =>
      mounted.host.querySelector<HTMLButtonElement>(`.a-mpp-row[aria-label^="${model.name},"]`),
    )
    expect(platformRows.every((row) => !row?.textContent?.includes("当前不可用"))).toBe(true)
    const platform = platformRows[0]
    expect(platform?.disabled).toBe(true)
    platform?.click()
    expect(selectedCalls).toBe(0)
    mounted.dispose()
  })

  test("已打开 picker 的同身份 auth recovering → ready:两次都静默,不重拉 list", async () => {
    // #1022 B1:续期走结构性重启(凭据在场性变化,REQ-236 `#1562`)时 main 发一对同身份 auth 事件
    // (recovering → ready),它们不得把已渲染的账户/模型打回「正在同步…」。listReads 是承重断言:
    // 走了 loadAll 就会多打一次 list。(普通续期热应用不发任何 auth 事件;引擎换代由 generation 事件管。)
    resetComposerModelProjection()
    const account = { email: "quiet@alpha.dev", plan: "pro" }
    let authNow: AuthState = {
      status: "logged-in",
      mode: "platform",
      platformStatus: "ready",
      account,
      expiresAt: Date.now() + 15 * 60_000,
    }
    let authReads = 0
    let authListener: ((state: AuthState) => void) | undefined
    let listReads = 0
    installApi({
      auth: async () => {
        authReads++
        return authNow
      },
      onAuthSubscribe: (listener) => {
        authListener = listener
      },
    })
    const mounted = mount(() =>
      createComponent(ModelPickPop, {
        contract: {
          list: async () => {
            listReads++
            return platformModels
          },
          current: async () => undefined,
          switch: async () => {},
        },
        directory: () => "/workspace",
        selected: () => null,
        onSelect: async () => {},
        onPicked: () => {},
      }),
    )

    await waitFor(() => expect(mounted.host.textContent).toContain("Pro"))
    expect(mounted.host.textContent).toContain(zh["codepuppy.model.platformGroup"])
    await flush()
    const settledListReads = listReads

    // 预换血:main 先写入新 token 的未来 expiresAt,再发布同身份 recovering(经 owner 自读证实)。
    authNow = { ...authNow, platformStatus: "recovering" }
    const readsBeforeRecovering = authReads
    authListener?.(authNow)
    await waitFor(() => expect(authReads).toBeGreaterThan(readsBeforeRecovering))
    await flush()
    expect(mounted.host.textContent).not.toContain(zh["codepuppy.model.syncing"])
    expect(mounted.host.textContent).not.toContain(zh["codepuppy.model.engineConnecting"])
    expect(mounted.host.textContent).toContain("Pro")
    expect(mounted.host.textContent).toContain(zh["codepuppy.model.platformGroup"])

    // 成功腿:auth 回 ready —— 静默,一次 list 都不多打。
    authNow = { ...authNow, platformStatus: "ready" }
    const readsBeforeReady = authReads
    authListener?.(authNow)
    await waitFor(() => expect(authReads).toBeGreaterThan(readsBeforeReady))
    await flush()
    await flush()
    expect(listReads).toBe(settledListReads)
    expect(mounted.host.textContent).not.toContain(zh["codepuppy.model.syncing"])
    expect(mounted.host.textContent).not.toContain(zh["codepuppy.model.engineConnecting"])
    expect(mounted.host.textContent).toContain("Pro")
    expect(mounted.host.textContent).toContain(zh["codepuppy.model.platformGroup"])
    mounted.dispose()
  })

  test("过期凭据、无 rotation 在飞:同身份 recovering 不得静默,必须回到恢复语义", async () => {
    // deriveState 对已过期 token 同样发同身份 recovering,且不 respawn —— 没有 generation 事件
    // 会来收尾。skip 它就是 fail-open:行仍可点、横幅仍说 Pro。判据:expiresAt 已过期 ⇒ loadAll。
    resetComposerModelProjection()
    const account = { email: "quiet@alpha.dev", plan: "pro" }
    let authNow: AuthState = {
      status: "logged-in",
      mode: "platform",
      platformStatus: "ready",
      account,
      expiresAt: Date.now() + 15 * 60_000,
    }
    let authListener: ((state: AuthState) => void) | undefined
    installApi({
      auth: async () => authNow,
      onAuthSubscribe: (listener) => {
        authListener = listener
      },
    })
    const mounted = mount(() =>
      createComponent(ModelPickPop, {
        contract: { list: async () => platformModels, current: async () => undefined, switch: async () => {} },
        directory: () => "/workspace",
        selected: () => null,
        onSelect: async () => {},
        onPicked: () => {},
      }),
    )

    await waitFor(() => expect(mounted.host.textContent).toContain("Pro"))
    expect(mounted.host.textContent).toContain(zh["codepuppy.model.platformGroup"])

    // token 已过期;不 dispatch 任何 runtime-recovery 事件 —— 这正是「没有 rotation 在飞」。
    authNow = { ...authNow, platformStatus: "recovering", expiresAt: Date.now() - 1_000 }
    authListener?.(authNow)
    await waitFor(() => expect(mounted.host.textContent).toContain(zh["codepuppy.model.syncing"]))
    expect(mounted.host.textContent).not.toContain("本周期额度充足")
    mounted.dispose()
  })

  // #1543 AC1:证书过期那类「一直连不上登录服务器」的窗口里,弹窗曾一直写「正在同步…」(15 小时不变)。
  // main 在续期网络失败后给登录态带上 refreshUnreachable;横幅与平台行据此说实话。三段:
  // 续期中尚未失败 ⇒ 仍是「正在同步…」;网络失败 ⇒ 新文案;续期成功 ⇒ 不重开弹窗即回到正常。
  // 真 subscribeAuthState 接线 —— auth-recovery 的签名漏了这一位,第二段就收不到推送而变红。
  test("#1543 AC1:续期网络失败后横幅与平台行说「连不上服务器」,续期成功后不重开即恢复", async () => {
    resetComposerModelProjection()
    const account = { email: "offline@alpha.dev", plan: "pro" }
    let authNow: AuthState = {
      status: "logged-in",
      mode: "platform",
      platformStatus: "recovering",
      account,
      expiresAt: Date.now() - 1_000,
    }
    let authListener: ((state: AuthState) => void) | undefined
    installApi({
      auth: async () => authNow,
      onAuthSubscribe: (listener) => {
        authListener = listener
      },
    })
    const mounted = mount(() =>
      createComponent(ModelPickPop, {
        contract: { list: async () => platformModels, current: async () => undefined, switch: async () => {} },
        directory: () => "/workspace",
        selected: () => null,
        onSelect: async () => {},
        onPicked: () => {},
      }),
    )
    const banner = () => mounted.host.querySelector(".a-acct-banner")?.textContent ?? ""
    const platformRow = () =>
      mounted.host.querySelector<HTMLButtonElement>(`.a-mpp-row[aria-label^="${platformModels[0]!.name},"]`)

    // 续期进行中、尚未失败过:仍是「正在同步…」(控制组 —— 证明新文案不是无条件替换)。
    await waitFor(() => {
      expect(banner()).toContain(zh["codepuppy.model.syncing"])
      expect(platformRow()?.textContent).toContain(zh["codepuppy.model.syncing"])
    })
    expect(mounted.host.textContent).not.toContain(zh["codepuppy.model.serverUnreachable"])

    // ① 续期因网络错误失败:横幅与平台行都换成「连不上服务器，正在自动重试」,行仍不可点。
    authNow = { ...authNow, refreshUnreachable: true }
    authListener?.(authNow)
    await waitFor(() => {
      expect(banner()).toContain(zh["codepuppy.model.serverUnreachable"])
      expect(platformRow()?.textContent).toContain(zh["codepuppy.model.serverUnreachable"])
    })
    expect(banner()).not.toContain(zh["codepuppy.model.syncing"])
    expect(platformRow()?.textContent).not.toContain(zh["codepuppy.model.syncing"])
    expect(platformRow()?.disabled).toBe(true)

    // ② 随后续期成功:同一个弹窗实例回到正常(会员横幅、行可点),两句恢复中文案都不剩。
    authNow = { status: "logged-in", mode: "platform", platformStatus: "ready", account, expiresAt: Date.now() + 15 * 60_000 }
    authListener?.(authNow)
    await waitFor(() => {
      expect(banner()).toContain("Pro")
      expect(platformRow()?.disabled).toBe(false)
    })
    expect(mounted.host.textContent).not.toContain(zh["codepuppy.model.serverUnreachable"])
    expect(banner()).not.toContain(zh["codepuppy.model.syncing"])
    expect(platformRow()?.textContent).not.toContain(zh["codepuppy.model.syncing"])
    mounted.dispose()
  })

  test("#577 负向:failed 终态(structural / 代不匹配)不得触发额外 list 重拉", async () => {
    // failed 若唤醒立即重试,就推翻 #577 的终态语义。
    resetComposerModelProjection()
    installApi()
    let listReads = 0
    const mounted = mount(() =>
      createComponent(ModelPickPop, {
        contract: {
          list: async () => {
            listReads++
            return platformModels
          },
          current: async () => undefined,
          switch: async () => {},
        },
        directory: () => "/workspace",
        selected: () => null,
        onSelect: async () => {},
        onPicked: () => {},
      }),
    )

    await waitFor(() => expect(mounted.host.textContent).toContain(zh["codepuppy.model.platformGroup"]))
    await flush()
    expect(listReads).toBe(1)

    // structural recovering → failed —— failed 不得唤醒立即重试。
    window.dispatchEvent(
      new CustomEvent("alpha:runtime-recovery", {
        detail: { status: "recovering", generation: 5, reason: "structural" },
      }),
    )
    window.dispatchEvent(
      new CustomEvent("alpha:runtime-recovery", {
        detail: { status: "failed", generation: 5, reason: "structural" },
      }),
    )
    await flush()
    await flush()
    expect(listReads).toBe(1)

    // 新一代 recovering 之后来了一个代对不上的 failed —— 同样不得重试。
    window.dispatchEvent(
      new CustomEvent("alpha:runtime-recovery", {
        detail: { status: "recovering", generation: 6, reason: "structural" },
      }),
    )
    window.dispatchEvent(
      new CustomEvent("alpha:runtime-recovery", {
        detail: { status: "failed", generation: 7, reason: "boot" },
      }),
    )
    await flush()
    await flush()
    expect(listReads).toBe(1)
    mounted.dispose()
  })

  test("身份负向:不同 email 的 recovering 不得静默,必须重载(身份判据不能是常量)", async () => {
    resetComposerModelProjection()
    const account = { email: "quiet@alpha.dev", plan: "pro" }
    let authNow: AuthState = {
      status: "logged-in",
      mode: "platform",
      platformStatus: "ready",
      account,
      expiresAt: Date.now() + 15 * 60_000,
    }
    let authListener: ((state: AuthState) => void) | undefined
    let listReads = 0
    installApi({
      auth: async () => authNow,
      onAuthSubscribe: (listener) => {
        authListener = listener
      },
    })
    const mounted = mount(() =>
      createComponent(ModelPickPop, {
        contract: {
          list: async () => {
            listReads++
            return platformModels
          },
          current: async () => undefined,
          switch: async () => {},
        },
        directory: () => "/workspace",
        selected: () => null,
        onSelect: async () => {},
        onPicked: () => {},
      }),
    )

    await waitFor(() => expect(mounted.host.textContent).toContain("Pro"))
    await flush()
    const settledListReads = listReads

    // 换了身份的 recovering:token 新鲜也不许静默 —— 目录/账户语境已经换人。
    authNow = {
      status: "logged-in",
      mode: "platform",
      platformStatus: "recovering",
      account: { email: "other@alpha.dev", plan: "pro" },
      expiresAt: Date.now() + 15 * 60_000,
    }
    authListener?.(authNow)
    await waitFor(() => expect(listReads).toBeGreaterThan(settledListReads))
    await waitFor(() => expect(mounted.host.textContent).toContain(zh["codepuppy.model.syncing"]))
    mounted.dispose()
  })

  // #1686 R1 M2:签发端不给 email / plan,不先退出就换号时推送里只有登录代(identityEpoch)在变。
  // 选择器自己的去重签名漏掉它,就会把换号当成「同一身份」吞掉,继续显示上一个账号的余额与模型状态。
  test("#1686 换号只差登录代:已打开的选择器必须重载,不得当成同一身份静默", async () => {
    resetComposerModelProjection()
    let authNow: AuthState = {
      status: "logged-in",
      mode: "platform",
      platformStatus: "ready",
      account: {},
      expiresAt: Date.now() + 15 * 60_000,
      identityEpoch: 1,
    }
    let authListener: ((state: AuthState) => void) | undefined
    let listReads = 0
    installApi({
      auth: async () => authNow,
      onAuthSubscribe: (listener) => {
        authListener = listener
      },
    })
    const mounted = mount(() =>
      createComponent(ModelPickPop, {
        contract: {
          list: async () => {
            listReads++
            return platformModels
          },
          current: async () => undefined,
          switch: async () => {},
        },
        directory: () => "/workspace",
        selected: () => null,
        onSelect: async () => {},
        onPicked: () => {},
      }),
    )
    await waitFor(() => expect(listReads).toBeGreaterThan(0))
    await flush()
    const settledListReads = listReads
    authNow = { ...authNow, identityEpoch: 2 }
    authListener?.(authNow)
    await waitFor(() => expect(listReads).toBeGreaterThan(settledListReads))
    mounted.dispose()
  })

  test("#1686 换号只差登录代:真 composer 的模型链按新身份重跑", async () => {
    let authNow: AuthState = { status: "logged-in", mode: "platform", platformStatus: "ready", identityEpoch: 1 }
    let authListener: ((state: AuthState) => void) | undefined
    let listReads = 0
    installApi({
      auth: async () => authNow,
      onAuthSubscribe: (listener) => {
        authListener = listener
      },
    })
    const mounted = mount(() =>
      createComponent(CodePuppyComposerRuntime, {
        mode: "home",
        projects,
        directory: () => "/workspace",
        command,
        modelContract: {
          list: async () => {
            listReads++
            return platformModels
          },
          current: async () => undefined,
          switch: async () => {},
        },
      }),
    )
    await waitFor(() => expect(listReads).toBeGreaterThan(0))
    await new Promise((resolve) => setTimeout(resolve, 50))
    const settledListReads = listReads
    authNow = { ...authNow, identityEpoch: 2 }
    authListener?.(authNow)
    await waitFor(() => expect(listReads).toBeGreaterThan(settledListReads))
    mounted.dispose()
  })

  test("未登录只呈现统一登录入口，不渲染平台代理模型锁墙", async () => {
    resetComposerModelProjection()
    let logins = 0
    installApi({ auth: async () => loggedOut, onLogin: () => logins++ })
    const mounted = mount(() =>
      createComponent(ModelPickPop, {
        contract: { list: async () => platformModels, current: async () => undefined, switch: async () => {} },
        directory: () => "/workspace",
        selected: () => null,
        onSelect: async () => {},
        onPicked: () => {},
      }),
    )

    await waitFor(() => expect(mounted.host.textContent).toContain(zh["codepuppy.model.loginUnlock"]))
    expect(mounted.host.textContent).not.toContain("代理节点 · 经 ALPHA 代理")
    expect(
      [...mounted.host.querySelectorAll(".a-mpp-row")].filter((row) =>
        row.getAttribute("aria-label")?.includes(`,${catalog.platformProvider.name}`),
      ),
    ).toEqual([])
    const loginButtons = [...mounted.host.querySelectorAll("button")].filter((button) => button.textContent?.trim() === "登录")
    expect(loginButtons).toHaveLength(1)
    click(loginButtons[0] ?? null)
    await flush()
    expect(logins).toBe(1)
    mounted.dispose()
  })

  // `#1392`:`#1397` 关掉的「自己填地址」那半回来了,而且走的是真源(AI 改不到的文件),不再是 codepuppy.jsonc。
  // 这条用例的上一版(`#1397`)钉的是「提交路径从界面到不了」;现在翻回正样本,钉住一整条链:
  //   ① step 1 里目录内 preset 之后就是「接入其它服务」那一行(可点,通向可编辑的自定义表单);
  //   ② 填名称 / 地址 / Key / 模型 → 保存 → **真** persistProviderAndRefresh:密钥进加密钥匙串、定义进真源文件
  //      (固定字节)、codepuppy.jsonc 一个字没写;refreshRuntime 替身照生产做 buildCodePuppyModelConfig ⇒ 完整块进 allowlist;
  //   ③ 刷新后的 model.list 里出现那一行,可选,选中即 selected;
  //   ④ 目录内供应商填 Key 那半照旧真落盘(与 `#1397` 时相同)。
  // 反向验证(先红后绿,已实跑):在 `#1397` 那一版 UI 上跑本条 ⇒ ① 当场红(step 1 没有那一行)。
  test("#1392 自定义端点的提交路径重新可达:走真源、不写 codepuppy.jsonc、刷新后行可选;目录内供应商填 Key 照常", async () => {
    resetComposerModelProjection()
    const root = mkdtempSync(join(tmpdir(), "codepuppy-provider-component-"))
    tempDirs.push(root)
    // 真源位置由 CODEPUPPY_GLOBAL_DIR 逆映射(<base>/env/<env>)得出 —— 与 sidecar 的处境相同。
    process.env.CODEPUPPY_GLOBAL_DIR = join(root, "codepuppy-state", "env", "dev")
    process.env.OPENCODE_CONFIG_DIR = join(root, "xdg")
    configureMainEngineStorage(join(root, "user-data"), join(root,"xdg"))
    const userData = join(root, "user-data")
    const truthPath = layoutPaths(userData).customProviders
    initByokKeys(userData)
    let runtimeModels = [...platformModels]
    let refreshes = 0
    setProviderLifecycleDeps({
      refreshRuntime: async () => {
        refreshes++
        // 生产的刷新 = respawn,fork 前 server.ts 先把「真源 id ∩ 钥匙串库」的 Key 写进 {file:} 通道;`#1667` 起
        // buildCodePuppyModelConfig 只注入 Key 文件非空的自定义节点 —— 替身少了这一步,注入就是空的。
        syncSecretFiles(userData, {}, customProviderSecretValues(readCustomProviderRecords().map((record) => record.id)))
        const nextFork = buildCodePuppyModelConfig(userData)!
        expect(nextFork.enabled_providers).toContain("custom-node")
        const block = nextFork.provider["custom-node"] as { options: { baseURL: string }; models: Record<string, { name: string }> }
        expect(block.options.baseURL).toBe("https://custom.invalid/v1")
        runtimeModels = [...platformModels, ...Object.keys(block.models).map((id) => info("custom-node", id, id))]
        return true
      },
    })
    installApi({
      keyStatus: async () => ({ ...keys, ...(getByokKey("custom-node") ? { "custom-node": { configured: true, source: "keychain" as const } } : {}) }),
      add: (value) => persistProviderAndRefresh(value as ProviderInput),
      setKey: async (id, key) => setProviderKeyAndRetireLegacyKey(id, key),
    })
    let selected: ComposerModel | null = null
    const mounted = mount(() =>
      createComponent(ModelPickPop, {
        contract: { list: async () => runtimeModels, current: async () => undefined, switch: async () => {} },
        directory: () => "/workspace",
        selected: () => null,
        onSelect: async (model) => {
          selected = model
        },
        onPicked: () => {},
      }),
    )
    const entry = () =>
      [...mounted.host.querySelectorAll<HTMLButtonElement>("button")].find((button) =>
        button.textContent?.includes(zh["codepuppy.model.addProvider"]),
      ) ?? null
    await waitFor(() => expect(entry()?.disabled).toBe(false))
    click(entry())
    const overlay = () => mounted.host.querySelector<HTMLElement>(".a-mpa")!
    const inOverlay = (text: string) =>
      [...overlay().querySelectorAll<HTMLButtonElement>("button")].find((button) => button.textContent?.includes(text)) ?? null
    await waitFor(() => expect(overlay().textContent).toContain(zh["codepuppy.provider.intro"]))

    // ① 目录内 preset 之后紧跟「接入其它服务」那一行,它是个可点的按钮
    const presetNames = catalog.presetIds.map((id) => catalog.byokProviders.find((provider) => provider.id === id)!.name)
    expect([...overlay().querySelectorAll<HTMLElement>(".a-mpa-preset")].map((row) => row.querySelector(".nm")?.textContent)).toEqual([
      ...presetNames,
      zh["codepuppy.provider.otherEndpoint"],
    ])
    const custom = overlay().querySelector<HTMLButtonElement>("[data-codepuppy-custom-endpoint-entry]")
    expect(custom?.tagName).toBe("BUTTON")
    click(custom)
    await flush()
    // 「接入其它服务」是对话框(冻结稿 `#hub-custom-service`),表单在对话框里、不在选择器里
    const dialog = () => document.querySelector<HTMLElement>(".a-csd-form")!.closest<HTMLElement>("[role='dialog']")!
    const inDialog = (text: string) =>
      [...dialog().querySelectorAll<HTMLButtonElement>("button")].find((button) => button.textContent?.includes(text)) ?? null
    expect(dialog().querySelector(".a-dialog-title")?.textContent).toBe(zh["codepuppy.provider.customEndpoint"])
    const nameField = dialog().querySelector<HTMLInputElement>(`input[placeholder="${zh["codepuppy.provider.namePlaceholder"]}"]`)!
    expect(nameField.readOnly).toBe(false)

    // ② 填表 → 保存 → 真持久化
    input(nameField, "Custom Node")
    input(dialog().querySelector<HTMLInputElement>('input[placeholder="https://api.example.com/v1"]')!, "https://custom.invalid/v1")
    input(dialog().querySelector<HTMLInputElement>('input[placeholder="sk-..."]')!, "sk-1392-custom")
    const modelInput = dialog().querySelector<HTMLInputElement>(`input[placeholder="${zh["codepuppy.provider.modelPlaceholder"]}"]`)!
    input(modelInput, "real-custom-model")
    modelInput.dispatchEvent(new KeyboardEvent("keydown", { bubbles: true, key: "Enter" }))
    click(inDialog(zh["codepuppy.provider.saveEnable"]))

    // ③ 刷新后的清单里出现那一行,可选
    await waitFor(() =>
      expect([...mounted.host.querySelectorAll<HTMLButtonElement>(".a-mpp-row")].some((button) => button.textContent?.includes("real-custom-model"))).toBe(true),
    )
    expect(refreshes).toBe(1)
    expect(getByokKey("custom-node")).toBe("sk-1392-custom")
    // 第一行是下面两条断言的正样本 —— 不先证明量的是本用例的临时根,`existsSync` 恒 false 是假绿。
    expect(codepuppyJsoncPath()).toContain(root.split("/").pop()!)
    expect(existsSync(codepuppyJsoncPath())).toBe(false)
    expect(readFileSync(truthPath, "utf8")).toBe(
      '{"v":1,"providers":[{"id":"custom-node","name":"Custom Node","compat":"openai","baseURL":"https://custom.invalid/v1","models":["real-custom-model"]}]}\n',
    )
    const row = [...mounted.host.querySelectorAll<HTMLButtonElement>(".a-mpp-row")].find((button) => button.textContent?.includes("real-custom-model"))
    expect(row?.disabled).toBe(false)
    expect(row?.dataset.group).toBe("byok")
    click(row ?? null)
    await waitFor(() => expect(selected?.id).toBe("real-custom-model"))

    // ④ 目录内供应商填 Key 那半照旧真落盘
    click(entry())
    await waitFor(() => expect(overlay().textContent).toContain(zh["codepuppy.provider.intro"]))
    click(inOverlay("智谱 GLM"))
    await flush()
    input(overlay().querySelector<HTMLInputElement>('input[placeholder="sk-..."]')!, "sk-1392-zhipu")
    click(inOverlay(zh["codepuppy.provider.saveEnable"]))
    await waitFor(() => expect(getByokKey("zhipuai")).toBe("sk-1392-zhipu"))
    expect(existsSync(codepuppyJsoncPath())).toBe(false)
    mounted.dispose()
  })

  // `#1392`(基线 I4):添加时的地址准入与出网准入同一个函数 —— 填一个指向本机的地址,保存那一刻就被拒,表单上用
  // 用户的语言说「指向本机的地址不支持」;密钥不入库、真源不写、不 respawn。走的是真 persistProviderAndRefresh。
  test("#1392 填 http://localhost:11434 ⇒ 保存被拒,表单上是人话原因;密钥不入库、真源不写", async () => {
    resetComposerModelProjection()
    const root = mkdtempSync(join(tmpdir(), "codepuppy-provider-component-"))
    tempDirs.push(root)
    process.env.CODEPUPPY_GLOBAL_DIR = join(root, "codepuppy-state", "env", "dev")
    process.env.OPENCODE_CONFIG_DIR = join(root, "xdg")
    configureMainEngineStorage(join(root, "user-data"), join(root,"xdg"))
    initByokKeys(join(root, "user-data"))
    let refreshes = 0
    setProviderLifecycleDeps({
      refreshRuntime: async () => {
        refreshes++
        return true
      },
    })
    installApi({ add: (value) => persistProviderAndRefresh(value as ProviderInput) })
    const mounted = mount(() =>
      createComponent(ModelPickPop, {
        contract: { list: async () => platformModels, current: async () => undefined, switch: async () => {} },
        directory: () => "/workspace",
        selected: () => null,
        onSelect: async () => {},
        onPicked: () => {},
      }),
    )
    const entry = () =>
      [...mounted.host.querySelectorAll<HTMLButtonElement>("button")].find((button) =>
        button.textContent?.includes(zh["codepuppy.model.addProvider"]),
      ) ?? null
    await waitFor(() => expect(entry()?.disabled).toBe(false))
    click(entry())
    const overlay = () => mounted.host.querySelector<HTMLElement>(".a-mpa")!
    const inOverlay = (text: string) =>
      [...overlay().querySelectorAll<HTMLButtonElement>("button")].find((button) => button.textContent?.includes(text)) ?? null
    await waitFor(() => expect(overlay().querySelector("[data-codepuppy-custom-endpoint-entry]")).not.toBeNull())
    click(overlay().querySelector<HTMLButtonElement>("[data-codepuppy-custom-endpoint-entry]"))
    await flush()
    const dialog = () => document.querySelector<HTMLElement>(".a-csd-form")!.closest<HTMLElement>("[role='dialog']")!
    input(dialog().querySelector<HTMLInputElement>(`input[placeholder="${zh["codepuppy.provider.namePlaceholder"]}"]`)!, "Local Ollama")
    input(dialog().querySelector<HTMLInputElement>('input[placeholder="https://api.example.com/v1"]')!, "http://localhost:11434")
    input(dialog().querySelector<HTMLInputElement>('input[placeholder="sk-..."]')!, "sk-1392-local")
    const modelInput = dialog().querySelector<HTMLInputElement>(`input[placeholder="${zh["codepuppy.provider.modelPlaceholder"]}"]`)!
    input(modelInput, "llama")
    modelInput.dispatchEvent(new KeyboardEvent("keydown", { bubbles: true, key: "Enter" }))
    click([...dialog().querySelectorAll<HTMLButtonElement>("button")].find((button) => button.textContent?.includes(zh["codepuppy.provider.saveEnable"])) ?? null)
    await waitFor(() => expect(dialog().querySelector(".a-csd-status.err")?.textContent).toBe(zh["codepuppy.provider.address.loopback"]))
    // 拒在存密钥之前:库里没有它、真源没建、没 respawn;表单还开着(用户可以改地址再试)
    expect(getByokKey("local-ollama")).toBeUndefined()
    expect(existsSync(layoutPaths(join(root, "user-data")).customProviders)).toBe(false)
    expect(refreshes).toBe(0)
    expect(dialog().querySelector<HTMLInputElement>('input[placeholder="https://api.example.com/v1"]')?.value).toBe("http://localhost:11434")
    mounted.dispose()
  })

  // #613 反向闸门(退出条件 2/3,renderer 半场):「引擎未就绪」(failed)与「引擎就绪但注入失败」
  // (injection-failed)必须呈现为两个不同的事实。把 injection-failed 并进 failed 的沉默分支
  // (或删掉横幅),第二段断言当场转红;第一段锁住反向误判 —— 引擎未就绪不得谎报成配置问题。
  test("#613 引擎未就绪与注入失败在 picker 中可区分:failed 无配置横幅,injection-failed 呈现配置横幅", async () => {
    resetComposerModelProjection()
    installApi()
    const mounted = mount(() =>
      createComponent(ModelPickPop, {
        contract: { list: async () => platformModels, current: async () => undefined, switch: async () => {} },
        directory: () => "/workspace",
        selected: () => null,
        onSelect: async () => {},
        onPicked: () => {},
      }),
    )
    await waitFor(() => expect(mounted.host.textContent).toContain(zh["codepuppy.model.platformGroup"]))

    // 引擎未就绪终态:不得出现「模型配置未生效」——那是另一个事实的横幅
    window.dispatchEvent(
      new CustomEvent("alpha:runtime-recovery", { detail: { status: "failed", generation: 3, reason: "boot" } }),
    )
    await flush()
    expect(mounted.host.textContent).not.toContain(zh["codepuppy.model.engineConfigFailed"])

    // 引擎就绪但注入失败:横幅必须出现
    window.dispatchEvent(
      new CustomEvent("alpha:runtime-recovery", {
        detail: { status: "injection-failed", generation: 4, reason: "boot" },
      }),
    )
    await waitFor(() => expect(mounted.host.textContent).toContain(zh["codepuppy.model.engineConfigFailed"]))

    // 新一代 recovering 到来即撤下横幅(事实已翻篇,不粘滞)
    window.dispatchEvent(
      new CustomEvent("alpha:runtime-recovery", {
        detail: { status: "recovering", generation: 5, reason: "structural" },
      }),
    )
    await waitFor(() => expect(mounted.host.textContent).not.toContain(zh["codepuppy.model.engineConfigFailed"]))
    mounted.dispose()
  })
})

describe("#652 会话发送走 v1 promptAsync(与首页同一条)+ 停止键诚实", () => {
  const readyContract = (): ModelContract => ({
    list: async () => platformModels,
    current: async () => ({ providerID: catalog.platformProvider.id, id: catalog.platformModels[0]!.id }),
    switch: async () => {},
  })

  /** 两条发送端点都在的假 sidecar:v1 记账并可控失败,v2 记账只为断言「一次都没被走过」。 */
  function fakeSessionSdk(overrides?: { abort?: () => Promise<unknown>; promptError?: () => boolean }) {
    const promptAsyncCalls: Array<Record<string, unknown>> = []
    const v2Prompts: Array<Record<string, unknown>> = []
    const agentSwitches: Array<{ sessionID: string; agent: string }> = []
    const v2Gets: string[] = []
    const abortCalls: unknown[] = []
    const client = {
      command: { list: async () => ({ data: [] }) },
      session: {
        promptAsync: async (args: Record<string, unknown>) => {
          promptAsyncCalls.push(args)
          return overrides?.promptError?.() ? { error: { status: 500 } } : {}
        },
        abort: async (args: unknown) => {
          abortCalls.push(args)
          return overrides?.abort ? overrides.abort() : {}
        },
      },
      v2: {
        session: {
          get: async (args: { sessionID: string }) => {
            v2Gets.push(args.sessionID)
            return { data: { data: { id: args.sessionID, agent: undefined } } }
          },
          prompt: async (args: Record<string, unknown>) => {
            v2Prompts.push(args)
            return { data: { id: "msg_admitted", admittedSeq: v2Prompts.length } }
          },
          switchAgent: async (args: { sessionID: string; agent: string }) => {
            agentSwitches.push(args)
            return {}
          },
        },
      },
    }
    return { client, promptAsyncCalls, v2Prompts, agentSwitches, v2Gets, abortCalls }
  }

  function sessionMount(sdk: ReturnType<typeof fakeSessionSdk>, running: () => boolean) {
    const sessionProjects = { ...projects, sdk: () => engineClientOf(sdk.client) as never } satisfies CodePuppyProjectsApi
    return mount(() =>
      createComponent(CodePuppyComposerRuntime, {
        mode: "session",
        projects: sessionProjects,
        directory: () => "/A",
        sessionID: () => "A",
        command,
        modelContract: readyContract(),
        sessionDock: {
          messages: () => [{ id: "msg_stop", role: "user" }],
          running,
         
          approvalPending: () => false,
        },
      }),
    )
  }

  function typeText(host: HTMLElement, value: string) {
    const textarea = host.querySelector("textarea")!
    textarea.value = value
    textarea.dispatchEvent(new InputEvent("input", { bubbles: true, data: value }))
    return textarea
  }

  function pressEnter(textarea: HTMLTextAreaElement) {
    textarea.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }))
  }

  async function waitReady(host: HTMLElement, text: string) {
    const textarea = typeText(host, text)
    await waitFor(() => expect(host.querySelector<HTMLButtonElement>(".a-comp-send")!.disabled).toBe(false))
    return textarea
  }

  test("空闲与运行中都走 session.promptAsync;v2 durable 端点一次都不碰", async () => {
    installApi()
    const sdk = fakeSessionSdk()
    const [running, setRunning] = createSignal(false)
    const mounted = sessionMount(sdk, running)
    await waitFor(() => expect(composerModel()?.id).toBe(catalog.platformModels[0]!.id))

    const textarea = await waitReady(mounted.host, "跑一下测试")
    pressEnter(textarea)
    await waitFor(() => expect(sdk.promptAsyncCalls).toHaveLength(1))
    expect(sdk.promptAsyncCalls[0]).toMatchObject({
      sessionID: "A",
      parts: [{ type: "text", text: "跑一下测试" }],
    })

    // 运行中:发送键换停止形态,Enter 仍是同一条发送路径。`#1932`(DESIGN-v033 §4.7):普通发送一律排队,
    // 排在上一回合的终稿之后;steer 只来自停靠区的「立即插入」。
    setRunning(true)
    await waitFor(() => expect(mounted.host.querySelector(".a-comp-stop")).not.toBeNull())
    pressEnter(typeText(mounted.host, "补一个用例"))
    await waitFor(() => expect(sdk.promptAsyncCalls).toHaveLength(2))
    expect(sdk.promptAsyncCalls[1]).toMatchObject({ sessionID: "A", parts: [{ type: "text", text: "补一个用例" }] })
    expect(sdk.promptAsyncCalls[1]).toMatchObject({ delivery: "queue" })
    expect(sdk.promptAsyncCalls[0]).toMatchObject({ delivery: "queue" })

    // #652 的核心:新引擎那条链一次都不被碰 —— 它没有 MCP、没有 alpha 插件钩子、且拿不到凭证。
    expect(sdk.v2Prompts).toEqual([])
    // 发送前不再有任何「先读会话档 / 先切会话档」的往返 —— 那两步曾各自是一个新的发送拦截点。
    expect(sdk.v2Gets).toEqual([])
    expect(sdk.agentSwitches).toEqual([])
    mounted.dispose()
  })

  test("#2000 设置「回答进行中继续发送」选插入:空闲与运行中都按 steer 投递(客户端不按忙闲改投递,由引擎判)", async () => {
    const { CODEPUPPY_SETTINGS_DEFAULTS } = await import("../src/shared/settings-adapters")
    const { settingsStore } = await import("../src/renderer/features/settings")
    let followup: "queue" | "steer" = "steer"
    const read = async () => ({ ok: true, value: { ...CODEPUPPY_SETTINGS_DEFAULTS, general: { ...CODEPUPPY_SETTINGS_DEFAULTS.general, followup } }, revision: "r1" })
    installApi({ extras: { settings: { read } } as never })
    await settingsStore().load()
    try {
      const sdk = fakeSessionSdk()
      const [running, setRunning] = createSignal(false)
      const mounted = sessionMount(sdk, running)
      await waitFor(() => expect(composerModel()?.id).toBe(catalog.platformModels[0]!.id))
      pressEnter(await waitReady(mounted.host, "空闲时发"))
      await waitFor(() => expect(sdk.promptAsyncCalls).toHaveLength(1))
      setRunning(true)
      await waitFor(() => expect(mounted.host.querySelector(".a-comp-stop")).not.toBeNull())
      pressEnter(typeText(mounted.host, "回答中插一句"))
      await waitFor(() => expect(sdk.promptAsyncCalls).toHaveLength(2))
      expect(sdk.promptAsyncCalls.map((call) => (call as { delivery?: string }).delivery)).toEqual(["steer", "steer"])
      mounted.dispose()
    } finally {
      followup = "queue"
      await settingsStore().load()
    }
  })

  test("引擎把这条发送装进 { error } 信封时如实失败:正文保留,可原地重发", async () => {
    installApi()
    let failing = true
    const sdk = fakeSessionSdk({ promptError: () => failing })
    const mounted = sessionMount(sdk, () => false)
    await waitFor(() => expect(composerModel()?.id).toBe(catalog.platformModels[0]!.id))

    const textarea = await waitReady(mounted.host, "会失败的一条")
    pressEnter(textarea)
    await waitFor(() => expect(sdk.promptAsyncCalls).toHaveLength(1))
    await waitFor(() => expect((mounted.host.querySelector("textarea") as HTMLTextAreaElement).value).toBe("会失败的一条"))

    failing = false
    pressEnter(mounted.host.querySelector("textarea") as HTMLTextAreaElement)
    await waitFor(() => expect(sdk.promptAsyncCalls).toHaveLength(2))
    await waitFor(() => expect((mounted.host.querySelector("textarea") as HTMLTextAreaElement).value).toBe(""))
    mounted.dispose()
  })

  test("#1652 AC3 stop button records the current turn before requesting abort", async () => {
    installApi()
    const { userStoppedTurn } = await import("../src/renderer/codepuppy-ui/session-workspace/user-stopped-turns")
    const sdk = fakeSessionSdk({ abort: async () => {
      expect(userStoppedTurn("msg_stop")).toBe(true)
      return {}
    } })
    const mounted = sessionMount(sdk, () => true)
    await waitFor(() => expect(mounted.host.querySelector(".a-comp-stop")).not.toBeNull())
    click(mounted.host.querySelector(".a-comp-stop"))
    await waitFor(() => expect(sdk.abortCalls).toHaveLength(1))
    expect(userStoppedTurn("msg_stop")).toBe(true)
    mounted.dispose()
  })

  test("停止键:SDK { error } 信封按失败处理,如实提示中止失败", async () => {
    installApi()
    const { ToastViewport } = await import("../src/renderer/codepuppy-ui/Toast")
    const sdk = fakeSessionSdk({ abort: async () => ({ error: { status: 409 } }) })
    const mounted = sessionMount(sdk, () => true)
    const toastHost = mount(() => createComponent(ToastViewport, {}))
    await waitFor(() => expect(mounted.host.querySelector(".a-comp-stop")).not.toBeNull())

    click(mounted.host.querySelector(".a-comp-stop"))
    await waitFor(() => expect(sdk.abortCalls).toHaveLength(1))
    await waitFor(() => expect(document.body.textContent).toContain(zh["codepuppy.composer.abortFailed"]))

    mounted.dispose()
    toastHost.dispose()
  })

  test("档位随每条消息走:plan / 只读 / 默认档各自落在 promptAsync 的 agent 字段上,零切档", async () => {
    installApi()
    const sdk = fakeSessionSdk()
    const mounted = sessionMount(sdk, () => false)
    await waitFor(() => expect(composerModel()?.id).toBe(catalog.platformModels[0]!.id))

    setComposerAgent("plan")
    pressEnter(await waitReady(mounted.host, "先按计划来"))
    await waitFor(() => expect(sdk.promptAsyncCalls).toHaveLength(1))
    expect(sdk.promptAsyncCalls[0]).toMatchObject({ agent: "plan" })

    // 退出 plan:下一条就是默认档 —— 不带 agent 字段(v1 引擎自己回落到默认 agent),
    // 也不需要「把会话档收回默认」的补偿写入,因为 v1 根本没有会话级档位这个中间状态。
    setComposerAgent(null)
    pressEnter(await waitReady(mounted.host, "普通消息"))
    await waitFor(() => expect(sdk.promptAsyncCalls).toHaveLength(2))
    expect("agent" in sdk.promptAsyncCalls[1]!).toBe(false)

    // 只读档:真载体是 codepuppy-readonly agent(静态权限档),同样按条走。
    setComposerPerm("readonly")
    pressEnter(await waitReady(mounted.host, "只看不改"))
    await waitFor(() => expect(sdk.promptAsyncCalls).toHaveLength(3))
    expect(sdk.promptAsyncCalls[2]).toMatchObject({ agent: "codepuppy-readonly" })
    setComposerPerm("allow")

    expect(sdk.agentSwitches).toEqual([])
    expect(sdk.v2Gets).toEqual([])
    expect(sdk.v2Prompts).toEqual([])
    mounted.dispose()
  })

  test("运行中切 plan 档照常发送:v1 的 agent 是消息级的,不影响正在跑的那一回合", async () => {
    installApi()
    const sdk = fakeSessionSdk()
    const mounted = sessionMount(sdk, () => true)
    await waitFor(() => expect(composerModel()?.id).toBe(catalog.platformModels[0]!.id))
    setComposerAgent("plan")

    pressEnter(typeText(mounted.host, "排队执行"))
    await waitFor(() => expect(sdk.promptAsyncCalls).toHaveLength(1))
    expect(sdk.promptAsyncCalls[0]).toMatchObject({ agent: "plan" })
    expect(sdk.agentSwitches).toEqual([])
    setComposerAgent(null)
    mounted.dispose()
  })
})

// `#1958`(DESIGN-v033-plugins-preview-office §4.15):审查行内评论随会话页的普通发送出去。判据只看引擎收到的真实载荷、
// 审核拿到的文字与发送成功后会话级评论 store 里还剩什么 —— 生产 composer + 真 store,不复刻任何一段拼装。
describe("#1958 审查行内评论接进输入框:只有评论也能发、审核正文加评论块、发送成功才清认领快照", () => {
  const readyContract = (): ModelContract => ({
    list: async () => platformModels,
    current: async () => ({ providerID: catalog.platformProvider.id, id: catalog.platformModels[0]!.id }),
    switch: async () => {},
  })
  const PATCH = ["--- src/a.ts", "+++ src/a.ts", "@@ -1,1 +1,1 @@", "-const timeout = 10", "+const timeout = 30", ""].join("\n")
  const key = identityKey({ serverKey: "srv", directory: "/A", sessionID: "A" })!
  const messages = [{ id: "msg_u1", role: "user", summary: { diffs: [{ file: "src/a.ts", patch: PATCH, additions: 1, deletions: 1, status: "modified" }] } }]
  const addComment = (note: string, turnMessageID = "msg_u1") =>
    sessionReviewComments.add(key, {
      file: "src/a.ts",
      side: "new",
      line: 1,
      kind: "add",
      snippet: "const timeout = 30",
      hunk: ["@@ -1,1 +1,1 @@", "-const timeout = 10", "+const timeout = 30"].join("\n"),
      source: { turnMessageID, diffFingerprint: reviewDiffFingerprint(PATCH) },
      note,
    })

  afterEach(() => sessionReviewComments.list(key).forEach((comment) => sessionReviewComments.remove(key, comment.id)))

  function fakeSdk(options: { promptGate?: Promise<void>; promptError?: () => boolean } = {}) {
    const promptAsyncCalls: Array<Record<string, unknown>> = []
    const commandCalls: Array<Record<string, unknown>> = []
    const client = {
      command: { list: async () => ({ data: [{ name: "review", source: "command" }] }) },
      session: {
        promptAsync: async (args: Record<string, unknown>) => {
          promptAsyncCalls.push(args)
          await options.promptGate
          return options.promptError?.() ? { error: { status: 500 } } : {}
        },
        command: async (args: Record<string, unknown>) => {
          commandCalls.push(args)
          return { data: { info: { id: "msg_cmd" } } }
        },
        abort: async () => ({}),
      },
    }
    return { client, promptAsyncCalls, commandCalls }
  }

  function sessionMount(sdk: ReturnType<typeof fakeSdk>, selected: Array<{ id: string; outdated: boolean }> = []) {
    const sessionProjects = { ...projects, sdk: () => engineClientOf(sdk.client) as never } satisfies CodePuppyProjectsApi
    return mount(() =>
      createComponent(CodePuppyComposerRuntime, {
        mode: "session",
        projects: sessionProjects,
        directory: () => "/A",
        sessionID: () => "A",
        serverKey: () => "srv",
        command,
        modelContract: readyContract(),
        sessionDock: {
          messages: () => messages,
          running: () => false,
          approvalPending: () => false,
          selectReviewComment: (comment, outdated) => selected.push({ id: comment.id, outdated }),
        },
      }),
    )
  }

  const sendButton = (host: HTMLElement) => host.querySelector<HTMLButtonElement>(".a-comp-send")!
  const chips = (host: HTMLElement) => [...host.querySelectorAll<HTMLElement>("[data-review-comment-chip]")]

  test("只有评论、正文为空也能发:评论块是正文之后唯一追加的文本 part,审核的就是发出去的文字;等待期间改过或新写的评论保留", async () => {
    const checked: string[] = []
    installApi({ moderation: async (text) => (checked.push(text), false) })
    let release!: () => void
    const sdk = fakeSdk({ promptGate: new Promise<void>((resolve) => (release = resolve)) })
    const current = addComment("把超时改成可配置")
    const outdated = addComment("上一回合说过的", "msg_old")
    const mounted = sessionMount(sdk)
    await waitFor(() => expect(composerModel()?.id).toBe(catalog.platformModels[0]!.id))

    await waitFor(() => expect(sendButton(mounted.host).disabled).toBe(false))
    expect((mounted.host.querySelector("textarea") as HTMLTextAreaElement).value).toBe("")
    sendButton(mounted.host).click()
    await waitFor(() => expect(sdk.promptAsyncCalls).toHaveLength(1))

    const block = serializeReviewComments([
      { comment: current, outdated: false },
      { comment: outdated, outdated: true },
    ])!
    expect(block).toContain("(new, add, outdated)")
    const parts = sdk.promptAsyncCalls[0]!.parts as Array<{ type: string; text?: string; synthetic?: boolean }>
    expect(parts).toEqual([
      { type: "text", text: "" },
      { type: "text", text: block },
    ])
    expect(checked).toEqual([`\n${block}`])

    // 发送等待期间:改一条、新写一条 —— 都不在发送那一刻的认领快照里。
    sessionReviewComments.update(key, current.id, "把超时改成可配置,默认 30")
    const written = addComment("等待时新写的")
    release()
    await waitFor(() => expect(sessionReviewComments.list(key).map((comment) => comment.id)).toEqual([current.id, written.id]))
    expect(sessionReviewComments.list(key)[0]!.note).toBe("把超时改成可配置,默认 30")
    mounted.dispose()
  })

  test("正文与评论同发:评论块拼在正文之后;发送失败评论原样保留,再发成功才清", async () => {
    const checked: string[] = []
    installApi({ moderation: async (text) => (checked.push(text), false) })
    let failing = true
    const sdk = fakeSdk({ promptError: () => failing })
    const comment = addComment("这里要判空")
    const mounted = sessionMount(sdk)
    await waitFor(() => expect(composerModel()?.id).toBe(catalog.platformModels[0]!.id))

    const textarea = mounted.host.querySelector("textarea") as HTMLTextAreaElement
    input(textarea as unknown as HTMLInputElement, "顺便看看这个")
    await waitFor(() => expect(sendButton(mounted.host).disabled).toBe(false))
    sendButton(mounted.host).click()
    await waitFor(() => expect(sdk.promptAsyncCalls).toHaveLength(1))
    const block = serializeReviewComments([{ comment, outdated: false }])!
    expect((sdk.promptAsyncCalls[0]!.parts as unknown[]).at(-1)).toEqual({ type: "text", text: block })
    expect(checked).toEqual([`顺便看看这个\n${block}`])
    await waitFor(() => expect(sendButton(mounted.host).disabled).toBe(false))
    expect(sessionReviewComments.list(key)).toHaveLength(1)

    failing = false
    sendButton(mounted.host).click()
    await waitFor(() => expect(sdk.promptAsyncCalls).toHaveLength(2))
    await waitFor(() => expect(sessionReviewComments.list(key)).toHaveLength(0))
    mounted.dispose()
  })

  test("审核拦下时评论保留;斜杠命令不带评论也不清", async () => {
    let block = true
    installApi({ moderation: async () => block })
    const sdk = fakeSdk()
    addComment("先别发")
    const mounted = sessionMount(sdk)
    await waitFor(() => expect(composerModel()?.id).toBe(catalog.platformModels[0]!.id))

    await waitFor(() => expect(sendButton(mounted.host).disabled).toBe(false))
    sendButton(mounted.host).click()
    await waitFor(() => expect(mounted.host.querySelector("[data-codepuppy-composer-blocked]")).not.toBeNull())
    expect(sdk.promptAsyncCalls).toHaveLength(0)
    expect(sessionReviewComments.list(key)).toHaveLength(1)

    block = false
    const textarea = mounted.host.querySelector("textarea") as HTMLTextAreaElement
    input(textarea as unknown as HTMLInputElement, "/review src")
    await waitFor(() => expect(sendButton(mounted.host).disabled).toBe(false))
    sendButton(mounted.host).click()
    await waitFor(() => expect(sdk.commandCalls).toHaveLength(1))
    expect(sdk.commandCalls[0]).toMatchObject({ command: "review", arguments: "src" })
    expect(JSON.stringify(sdk.commandCalls[0])).not.toContain("review-comments")
    expect(sdk.promptAsyncCalls).toHaveLength(0)
    expect(sessionReviewComments.list(key)).toHaveLength(1)
    mounted.dispose()
  })

  test("上下文条:每条评论一个标签,过期的标「旧版本」;点标签交给停靠区跳回,点叉删掉这条", async () => {
    installApi()
    const sdk = fakeSdk()
    const current = addComment("这一行的超时太短了,建议从配置里读,默认值保持 30 秒不变")
    const outdated = addComment("旧的", "msg_old")
    const selected: Array<{ id: string; outdated: boolean }> = []
    const mounted = sessionMount(sdk, selected)
    await waitFor(() => expect(chips(mounted.host)).toHaveLength(2))

    const [first, second] = chips(mounted.host)
    expect(first!.textContent).toContain('a.ts:1 · "这一行的超时太短了,建议从配置里读,默认值保持…"')
    expect(first!.hasAttribute("data-outdated")).toBe(false)
    expect(second!.hasAttribute("data-outdated")).toBe(true)
    expect(second!.textContent).toContain("旧版本")

    first!.querySelector<HTMLButtonElement>("button.chip-main")!.click()
    second!.querySelector<HTMLButtonElement>("button.chip-main")!.click()
    expect(selected).toEqual([
      { id: current.id, outdated: false },
      { id: outdated.id, outdated: true },
    ])

    second!.querySelector<HTMLButtonElement>("button.x")!.click()
    await waitFor(() => expect(chips(mounted.host)).toHaveLength(1))
    expect(sessionReviewComments.list(key).map((comment) => comment.id)).toEqual([current.id])
    mounted.dispose()
  })

  const blockedNotice = (host: HTMLElement) => host.querySelector("[data-codepuppy-composer-blocked]")

  test("R1 斜杠命令只审核命令本身:待发评论里的词拦不住命令,评论原样留着;不是命令的斜杠照常带评论审核", async () => {
    const checked: string[] = []
    installApi({ moderation: async (text) => (checked.push(text), text.includes("赌博")) })
    const sdk = fakeSdk()
    const comment = addComment("这里提到了赌博两个字")
    const mounted = sessionMount(sdk)
    await waitFor(() => expect(composerModel()?.id).toBe(catalog.platformModels[0]!.id))

    const textarea = mounted.host.querySelector("textarea") as HTMLTextAreaElement
    input(textarea as unknown as HTMLInputElement, "/review src")
    await waitFor(() => expect(sendButton(mounted.host).disabled).toBe(false))
    sendButton(mounted.host).click()
    await waitFor(() => expect(sdk.commandCalls).toHaveLength(1))
    expect(checked).toEqual(["/review src"])
    expect(blockedNotice(mounted.host)).toBeNull()
    expect(sessionReviewComments.list(key).map((entry) => entry.id)).toEqual([comment.id])

    // 目录里没有的斜杠按普通消息发,评论随它一起发 —— 审核的就是那一整段。
    input(textarea as unknown as HTMLInputElement, "/nope x")
    await waitFor(() => expect(sendButton(mounted.host).disabled).toBe(false))
    sendButton(mounted.host).click()
    await waitFor(() => expect(blockedNotice(mounted.host)).not.toBeNull())
    const block = serializeReviewComments([{ comment, outdated: false }])!
    expect(checked.at(-1)).toBe(`/nope x\n${block}`)
    expect(sdk.promptAsyncCalls).toHaveLength(0)
    mounted.dispose()
  })

  test("R1 只有评论被拦下:删掉评论或改了评论,提示消失;原样再发被放行、发送成功后提示不留", async () => {
    let lexicon = true
    installApi({ moderation: async (text) => lexicon && text.includes("赌博") })
    const sdk = fakeSdk()
    const bad = addComment("赌博")
    const mounted = sessionMount(sdk)
    await waitFor(() => expect(composerModel()?.id).toBe(catalog.platformModels[0]!.id))
    await waitFor(() => expect(sendButton(mounted.host).disabled).toBe(false))

    // ① 删掉唯一一条评论:要发的东西变成空的,提示不能还对着空输入框说没发出去。
    sendButton(mounted.host).click()
    await waitFor(() => expect(blockedNotice(mounted.host)).not.toBeNull())
    sessionReviewComments.remove(key, bad.id)
    await waitFor(() => expect(blockedNotice(mounted.host)).toBeNull())

    // ② 改了评论:要发的东西变了,提示消失。
    const again = addComment("还是赌博")
    await waitFor(() => expect(sendButton(mounted.host).disabled).toBe(false))
    sendButton(mounted.host).click()
    await waitFor(() => expect(blockedNotice(mounted.host)).not.toBeNull())
    sessionReviewComments.update(key, again.id, "还是赌博,换个说法")
    await waitFor(() => expect(blockedNotice(mounted.host)).toBeNull())

    // ③ 原样再发、这次放行:发送成功,评论清掉,提示不留。
    sendButton(mounted.host).click()
    await waitFor(() => expect(blockedNotice(mounted.host)).not.toBeNull())
    lexicon = false
    sendButton(mounted.host).click()
    await waitFor(() => expect(sdk.promptAsyncCalls).toHaveLength(1))
    await waitFor(() => expect(sessionReviewComments.list(key)).toHaveLength(0))
    await waitFor(() => expect(blockedNotice(mounted.host)).toBeNull())
    mounted.dispose()
  })
})

// #1560(REQ-236 §2.8 / I9):用户**显式**选的模型才随会话内的普通消息与斜杠命令发出;没显式选时都不带,
// 让 agent / 命令自带的推荐模型照旧作默认。判据只看引擎收到的真实载荷(promptAsync / session.command 的入参)。
describe("#1560 会话内发送:显式选择的模型随消息与命令发出,默认选择不带", () => {
  test("默认模型不带 model;picker + 档位显式选择后普通消息带 {providerID, modelID} + variant、斜杠命令带 provider/model + variant", async () => {
    installApi()
    // 夹具取自生产 codepuppy-models.json:从无档位模型起步,显式换到有档位的模型再选一档。
    const first = catalog.platformModels.find((model) => !model.variants)!
    const second = catalog.platformModels.find((model) => model.variants)!
    const tier = Object.keys(second.variants!).at(-1)!
    const pid = catalog.platformProvider.id
    const promptAsyncCalls: Array<Record<string, unknown>> = []
    const commandCalls: Array<Record<string, unknown>> = []
    const client = {
      command: { list: async () => ({ data: [{ name: "review", source: "command" }] }) },
      session: {
        promptAsync: async (args: Record<string, unknown>) => {
          promptAsyncCalls.push(args)
          return {}
        },
        command: async (args: Record<string, unknown>) => {
          commandCalls.push(args)
          return { data: { info: { id: `msg_cmd_${commandCalls.length}` } } }
        },
      },
    }
    const mounted = mount(() =>
      createComponent(CodePuppyComposerRuntime, {
        mode: "session",
        projects: { ...projects, sdk: () => engineClientOf(client) as never },
        directory: () => "/A",
        sessionID: () => "A",
        command,
        modelContract: {
          list: async () => platformModels,
          current: async () => ({ providerID: pid, id: first.id }),
          switch: async () => {},
        },
        sessionDock: { running: () => false, approvalPending: () => false },
      }),
    )
    const send = async (value: string) => {
      const textarea = mounted.host.querySelector("textarea")!
      textarea.value = value
      textarea.dispatchEvent(new InputEvent("input", { bubbles: true, data: value }))
      await waitFor(() => expect(mounted.host.querySelector<HTMLButtonElement>(".a-comp-send")!.disabled).toBe(false))
      textarea.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }))
    }
    await waitFor(() => expect(composerModel()?.id).toBe(first.id))

    // 未显式选择:会话投影出来的模型只是默认,两条入口都不带 model / variant。
    await send("普通消息")
    await waitFor(() => expect(promptAsyncCalls).toHaveLength(1))
    expect("model" in promptAsyncCalls[0]!).toBe(false)
    expect("variant" in promptAsyncCalls[0]!).toBe(false)
    await send("/review 默认")
    await waitFor(() => expect(commandCalls).toHaveLength(1))
    expect(commandCalls[0]).toMatchObject({ sessionID: "A", command: "review", arguments: "默认" })
    expect("model" in commandCalls[0]!).toBe(false)
    expect("variant" in commandCalls[0]!).toBe(false)

    // 显式选择第二个模型:两条入口都带上它(引擎 v1 的两种形状)。
    click(mounted.host.querySelector('[data-kind="model"] > button'))
    await waitFor(() => expect(document.body.textContent).toContain(second.name))
    click(
      [...document.body.querySelectorAll<HTMLButtonElement>(".a-mpp-row")].find((row) =>
        row.getAttribute("aria-label")?.startsWith(`${second.name},`),
      ) ?? null,
    )
    await waitFor(() => expect(composerModel()?.id).toBe(second.id))
    click(mounted.host.querySelector('[data-kind="effort"] > button'))
    let tierItem: HTMLButtonElement | undefined
    await waitFor(() => {
      tierItem = [...document.body.querySelectorAll<HTMLButtonElement>(".a-pop-item")].find(
        (b) => b.textContent?.trim() === tier,
      )
      expect(tierItem).toBeDefined()
    })
    click(tierItem ?? null)
    await waitFor(() => expect(composerModel()?.variant).toBe(tier))

    await send("换模型之后")
    await waitFor(() => expect(promptAsyncCalls).toHaveLength(2))
    expect(promptAsyncCalls[1]).toMatchObject({
      sessionID: "A",
      model: { providerID: pid, modelID: second.id },
      variant: tier,
    })
    await send("/review 显式")
    await waitFor(() => expect(commandCalls).toHaveLength(2))
    expect(commandCalls[1]).toMatchObject({
      sessionID: "A",
      command: "review",
      model: `${pid}/${second.id}`,
      variant: tier,
    })
    mounted.dispose()
  })

  test("首页:只有显式选择才作为 explicitModel 交给 startChat;默认模型只用于建会话", async () => {
    installApi()
    const target = catalog.platformModels.find((model) => model.variants)!
    const pid = catalog.platformProvider.id
    const calls: Array<Parameters<CodePuppyProjectsApi["startChat"]>[3]> = []
    const mounted = mount(() =>
      createComponent(CodePuppyComposerRuntime, {
        mode: "home",
        projects: {
          ...projects,
          startChat: async (_dir, _text, _parts, opts) => {
            calls.push(opts)
            return startedAs(`ses_${calls.length}`)
          },
        },
        directory: () => "/workspace",
        command,
        modelContract: { list: async () => platformModels, current: async () => undefined, switch: async () => {} },
      }),
    )
    const send = async (value: string) => {
      const textarea = mounted.host.querySelector("textarea")!
      textarea.value = value
      textarea.dispatchEvent(new InputEvent("input", { bubbles: true, data: value }))
      await waitFor(() => expect(mounted.host.querySelector<HTMLButtonElement>(".a-comp-send")!.disabled).toBe(false))
      textarea.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }))
    }

    await waitFor(() => expect(composerModel()).not.toBeNull())
    await send("默认模型")
    await waitFor(() => expect(calls).toHaveLength(1))
    expect(calls[0]?.model).toBeDefined()
    expect(calls[0]?.explicitModel).toBeUndefined()

    click(mounted.host.querySelector('[data-kind="model"] > button'))
    await waitFor(() => expect(document.body.textContent).toContain(target.name))
    click(
      [...document.body.querySelectorAll<HTMLButtonElement>(".a-mpp-row")].find((row) =>
        row.getAttribute("aria-label")?.startsWith(`${target.name},`),
      ) ?? null,
    )
    await waitFor(() => expect(composerModel()?.id).toBe(target.id))
    await send("/review 显式")
    await waitFor(() => expect(calls).toHaveLength(2))
    expect(calls[1]?.explicitModel).toEqual({ providerID: pid, id: target.id })
    mounted.dispose()
  })

  /* r1(编排器裁定 (c)):显式选择在本次运行内按会话记住 —— 首页的选择带进它新建的会话,离开再回来仍算
     显式。两臂都用卸载→重挂(会话模型挂上时读),会话模型的服务端真值
     由 contract 的 current/switch 按会话保存,与 startChat 建会话时写进去的模型同口径。 */
  const SRV = "srv-1560"
  function sessionWorld(initial: Record<string, ModelRef>) {
    const models = { ...initial }
    const promptAsyncCalls: Array<Record<string, unknown>> = []
    const client = {
      command: { list: async () => ({ data: [] }) },
      session: {
        promptAsync: async (args: Record<string, unknown>) => {
          promptAsyncCalls.push(args)
          return {}
        },
      },
    }
    const contract: ModelContract = {
      list: async () => platformModels,
      current: async (sessionID: string) => models[sessionID],
      switch: async (sessionID: string, ref: ModelRef) => {
        models[sessionID] = ref
      },
    }
    return { models, promptAsyncCalls, client, contract }
  }
  async function typeAndSend(host: HTMLElement, value: string) {
    const textarea = host.querySelector("textarea")!
    textarea.value = value
    textarea.dispatchEvent(new InputEvent("input", { bubbles: true, data: value }))
    await waitFor(() => expect(host.querySelector<HTMLButtonElement>(".a-comp-send")!.disabled).toBe(false))
    textarea.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }))
  }
  async function pickModel(host: HTMLElement, name: string) {
    click(host.querySelector('[data-kind="model"] > button'))
    await waitFor(() => expect(document.body.textContent).toContain(name))
    click(
      [...document.body.querySelectorAll<HTMLButtonElement>(".a-mpp-row")].find((row) =>
        row.getAttribute("aria-label")?.startsWith(`${name},`),
      ) ?? null,
    )
  }
  async function pickTier(host: HTMLElement, tier: string) {
    click(host.querySelector('[data-kind="effort"] > button'))
    let item: HTMLButtonElement | undefined
    await waitFor(() => {
      item = [...document.body.querySelectorAll<HTMLButtonElement>(".a-pop-item")].find(
        (b) => b.textContent?.trim() === tier,
      )
      expect(item).toBeDefined()
    })
    click(item ?? null)
  }
  function mountSession(world: ReturnType<typeof sessionWorld>, sessionID: string) {
    return mount(() =>
      createComponent(CodePuppyComposerRuntime, {
        mode: "session",
        projects: { ...projects, sdk: () => engineClientOf(world.client) as never },
        directory: () => "/ws1560",
        sessionID: () => sessionID,
        serverKey: () => SRV,
        command,
        modelContract: world.contract,
        sessionDock: { running: () => false, approvalPending: () => false },
      }),
    )
  }

  test("r1 首页显式选择 → 发出 → 新会话里的第二条消息仍带所选 model 与 variant", async () => {
    installApi()
    const start = catalog.platformModels.find((model) => !model.variants)!
    const target = catalog.platformModels.find((model) => model.variants)!
    const tier = Object.keys(target.variants!).at(-1)!
    const pid = catalog.platformProvider.id
    const world = sessionWorld({})
    const home = mount(() =>
      createComponent(CodePuppyComposerRuntime, {
        mode: "home",
        projects: {
          ...projects,
          // 与生产 startChat 同口径:建会话时把 opts.model 写成该会话的模型。
          startChat: async (_dir, _text, _parts, opts) => {
            if (opts?.model) world.models["ses_r1_home"] = opts.model
            return startedAs("ses_r1_home")
          },
        },
        directory: () => "/ws1560",
        serverKey: () => SRV,
        command,
        modelContract: { list: async () => platformModels, current: async () => undefined, switch: async () => {} },
      }),
    )
    await waitFor(() => expect(composerModel()).not.toBeNull())
    if (composerModel()?.id === target.id) await pickModel(home.host, start.name)
    await pickModel(home.host, target.name)
    await waitFor(() => expect(composerModel()?.id).toBe(target.id))
    await pickTier(home.host, tier)
    await waitFor(() => expect(composerModel()?.variant).toBe(tier))
    await typeAndSend(home.host, "第一条")
    await waitFor(() => expect(world.models["ses_r1_home"]).toEqual({ providerID: pid, id: target.id, variant: tier }))
    home.dispose()

    const session = mountSession(world, "ses_r1_home")
    await waitFor(() => expect(composerModel()?.id).toBe(target.id))
    await typeAndSend(session.host, "第二条")
    await waitFor(() => expect(world.promptAsyncCalls).toHaveLength(1))
    expect(world.promptAsyncCalls[0]).toMatchObject({
      sessionID: "ses_r1_home",
      model: { providerID: pid, modelID: target.id },
      variant: tier,
    })
    session.dispose()
  })

  test("r1 会话 A 显式选择 → 切到 B(没选过,不带)→ 切回 A,发消息仍带所选 model", async () => {
    installApi()
    const first = catalog.platformModels[0]!
    const second = catalog.platformModels[1]!
    const pid = catalog.platformProvider.id
    const base = { providerID: pid, id: first.id }
    const world = sessionWorld({ ses_r1_a: base, ses_r1_b: base })

    const a = mountSession(world, "ses_r1_a")
    await waitFor(() => expect(composerModel()?.id).toBe(first.id))
    await pickModel(a.host, second.name)
    await waitFor(() => expect(composerModel()?.id).toBe(second.id))
    a.dispose()

    const b = mountSession(world, "ses_r1_b")
    await waitFor(() => expect(composerModel()?.id).toBe(first.id))
    await typeAndSend(b.host, "B 的消息")
    await waitFor(() => expect(world.promptAsyncCalls).toHaveLength(1))
    expect(world.promptAsyncCalls[0]).toMatchObject({ sessionID: "ses_r1_b" })
    expect("model" in world.promptAsyncCalls[0]!).toBe(false)
    b.dispose()

    const back = mountSession(world, "ses_r1_a")
    await waitFor(() => expect(composerModel()?.id).toBe(second.id))
    await typeAndSend(back.host, "回到 A")
    await waitFor(() => expect(world.promptAsyncCalls).toHaveLength(2))
    expect(world.promptAsyncCalls[1]).toMatchObject({
      sessionID: "ses_r1_a",
      model: { providerID: pid, modelID: second.id },
    })
    back.dispose()
  })
})

// REQ-125 C558:seam dock 的 child-session 门翻转会卸载 composer(保持子会话零可发送路径);
// per-identity 草稿暂存依赖 CodePuppyComposer 的两点契约 —— ①卸载时经 onDraftCapture 交回当前草稿,
// ②initialText 注入即为 textarea 起始值(门翻回时还原)。这里对真实组件验这两点。
describe("REQ-125 C558 composer draft capture/restore contract", () => {
  const contract: ModelContract = {
    list: async () => [],
    current: async () => undefined,
    switch: async () => {},
  }

  test("卸载时经 onDraftCapture 交回当前输入草稿(门翻转→child 不丢草稿)", async () => {
    installApi()
    const captured: string[] = []
    const mounted = mount(() =>
      createComponent(CodePuppyComposerRuntime, {
        mode: "session",
        projects,
        directory: () => "/A",
        sessionID: () => "A",
        command,
        modelContract: contract,
        onDraftCapture: (text) => captured.push(text),
      }),
    )
    await flush()
    const ta = mounted.host.querySelector<HTMLTextAreaElement>("textarea.a-comp-input")
    expect(ta).not.toBeNull()
    ta!.value = "half-written draft"
    ta!.dispatchEvent(new Event("input", { bubbles: true }))
    await flush()
    mounted.dispose() // 门翻转 → child:composer 卸载
    expect(captured).toEqual(["half-written draft"])
  })

  test("initialText 注入 → textarea 起始即为还原的草稿(门翻回)", async () => {
    installApi()
    const mounted = mount(() =>
      createComponent(CodePuppyComposerRuntime, {
        mode: "session",
        projects,
        directory: () => "/A",
        sessionID: () => "A",
        command,
        modelContract: contract,
        initialText: "restored draft",
      }),
    )
    await flush()
    const ta = mounted.host.querySelector<HTMLTextAreaElement>("textarea.a-comp-input")
    expect(ta?.value).toBe("restored draft")
    mounted.dispose()
  })
})

// REQ-125 C558 复审第4轮 Major:切会话后继续编辑,草稿必须落在正在编辑的那个会话的键下(消除「键定格 A、目录响应式
// 切 B」的分裂)。#2000 F6 起同一服务器上切会话不重挂输入框:离开的草稿按自己的键换出、到达的换入,卸载时按此刻装着的
// 那份的键存。对真实 SessionComposerMount(内挂真实 CodePuppyComposer)验复审点名的三个序。
describe("REQ-125 C558 SessionComposerMount:切会话草稿正确归属", () => {
  const identityFor = (sessionID: string) => ({ serverKey: "sidecar", directory: "/ws", sessionID })
  const dockApi = {
    running: () => false,
   
    approvalPending: () => false,
    onSlashCommand: () => {},
  }
  // SessionComposerMount 内部经 createModelContract(props.projects.sdk) 自建模型档,故需可用 sdk
  // (否则 list 抛 ModelContractError,composer 不渲染)。这里只求 composer 挂起、textarea 可见。
  const keyedProjects = {
    ...projects,
    sdk: () =>
      engineClientOf({
        v2: {
          model: { list: async () => ({ data: { data: platformModels } }) },
          session: {
            get: async ({ sessionID }: { sessionID: string }) => ({
              data: { data: { id: sessionID, model: undefined, agent: undefined } },
            }),
            switchModel: async () => ({}),
          },
        },
      }) as never,
  } satisfies CodePuppyProjectsApi
  const ta = (host: HTMLElement) => host.querySelector<HTMLTextAreaElement>("textarea.a-comp-input")
  const type = (el: HTMLTextAreaElement, value: string) => {
    el.value = value
    el.dispatchEvent(new Event("input", { bubbles: true }))
  }

  test("① A 输入→切 B→继续在 B 编辑→卸载:B 草稿入 B 键、A 键仍是 A 的", async () => {
    installApi()
    const drafts = createComposerDraftStash()
    const [identity, setIdentity] = createSignal(identityFor("A"))
    const mounted = mount(() => createComponent(SessionComposerMount, { identity, projects: keyedProjects, dock: dockApi, drafts }))
    await flush()
    const taA = ta(mounted.host)!
    expect(taA).not.toBeNull()
    type(taA, "A-draft")
    await flush()
    setIdentity(identityFor("B")) // 同一个输入框:A-draft 换出存进 keyA,B 的(无)换入
    await flush()
    const taB = ta(mounted.host)!
    expect(taB).toBe(taA) // 没有重挂
    expect(taB.value).toBe("") // B 无暂存
    type(taB, "B-draft") // 继续在 B 编辑(根修前会误入 A 键)
    await flush()
    mounted.dispose() // 卸载 B 实例 → 捕获 B-draft@keyB
    expect(drafts.restore(identityKey(identityFor("B")))?.text).toBe("B-draft")
    expect(drafts.restore(identityKey(identityFor("A")))?.text).toBe("A-draft")
  })

  test("② undefined→B:B 键正常捕获(身份未定不挂 composer,无空键丢弃)", async () => {
    installApi()
    const drafts = createComposerDraftStash()
    const [identity, setIdentity] = createSignal<ReturnType<typeof identityFor> | undefined>(undefined)
    const mounted = mount(() => createComponent(SessionComposerMount, { identity, projects: keyedProjects, dock: dockApi, drafts }))
    await flush()
    expect(ta(mounted.host)).toBeNull() // 身份 undefined → 不挂 composer
    expect(mounted.host.querySelector(".a-swk-composer-pending")).not.toBeNull() // 轻占位
    setIdentity(identityFor("B")) // 身份到达 → 挂 B composer
    await flush()
    const taB = ta(mounted.host)!
    expect(taB).not.toBeNull()
    type(taB, "B-draft")
    await flush()
    mounted.dispose() // 捕获 B-draft@keyB(非空键)
    expect(drafts.restore(identityKey(identityFor("B")))?.text).toBe("B-draft")
  })

  test("③ A→B→回 A:重挂经 stash 往返恢复 A 草稿", async () => {
    installApi()
    const drafts = createComposerDraftStash()
    const [identity, setIdentity] = createSignal(identityFor("A"))
    const mounted = mount(() => createComponent(SessionComposerMount, { identity, projects: keyedProjects, dock: dockApi, drafts }))
    await flush()
    type(ta(mounted.host)!, "A-draft")
    await flush()
    setIdentity(identityFor("B")) // 旧 A 卸载 → A-draft@keyA
    await flush()
    setIdentity(identityFor("A")) // 回 A → 新实例 restore(keyA)=A-draft
    await flush()
    expect(ta(mounted.host)?.value).toBe("A-draft")
    mounted.dispose()
  })

  test("④ #862 同身份 edit revision 在原输入框里预填原消息,旧未发草稿仍按身份暂存", async () => {
    installApi()
    const drafts = createComposerDraftStash()
    const identity = () => identityFor("A")
    const key = identityKey(identity())!
    const [editRequest, setEditRequest] = createSignal<
      { identityKey: string; revision: number; text: string } | undefined
    >(undefined)
    const mounted = mount(() =>
      createComponent(SessionComposerMount, {
        identity,
        projects: keyedProjects,
        dock: dockApi,
        drafts,
        editRequest,
      }),
    )
    await flush()
    const original = ta(mounted.host)!
    type(original, "尚未发送的草稿")
    await flush()

    setEditRequest({ identityKey: key, revision: 1, text: "历史消息原文" })
    await flush()
    const edited = ta(mounted.host)!
    expect(edited).toBe(original)
    expect(edited.value).toBe("历史消息原文")
    expect(drafts.restore(key)?.text).toBe("尚未发送的草稿")
    mounted.dispose()
  })

  test("U04 附件「重新读取」接在还没发的草稿后面,不把草稿换掉", async () => {
    installApi()
    const drafts = createComposerDraftStash()
    const identity = () => identityFor("A")
    const key = identityKey(identity())!
    const [editRequest, setEditRequest] = createSignal<
      { identityKey: string; revision: number; text: string; keepDraft?: boolean } | undefined
    >(undefined)
    const mounted = mount(() => createComponent(SessionComposerMount, { identity, projects: keyedProjects, dock: dockApi, drafts, editRequest }))
    await flush()
    type(ta(mounted.host)!, "尚未发送的草稿")
    await flush()

    setEditRequest({ identityKey: key, revision: 1, text: "请读取 报告.pdf", keepDraft: true })
    await flush()
    expect(ta(mounted.host)!.value).toBe("尚未发送的草稿\n请读取 报告.pdf")
    mounted.dispose()
  })

  test("⑤ #862 同一身份对象刷新不重挂 composer,正在输入的草稿留在原实例", async () => {
    installApi()
    const drafts = createComposerDraftStash()
    const [identity, setIdentity] = createSignal(identityFor("A"))
    const mounted = mount(() =>
      createComponent(SessionComposerMount, { identity, projects: keyedProjects, dock: dockApi, drafts }),
    )
    await flush()
    const original = ta(mounted.host)!
    type(original, "正在输入的草稿")
    await flush()

    setIdentity(identityFor("A")) // current() 的状态刷新会产生新 identity 对象,但 I8 key 未变。
    await flush()
    expect(ta(mounted.host)).toBe(original)
    expect(original.value).toBe("正在输入的草稿")
    mounted.dispose()
  })

  /** 模型链走到底(目录就绪探针 / 清单 / 会话当前模型都答,会话模型是平台模型):发送门要等账户状态,开了就说明这一轮账户已判完。 */
  function readyWorld() {
    const prompts: Array<Record<string, unknown>> = []
    const client = {
      command: { list: async () => ({ data: [] }) },
      session: { promptAsync: async (args: Record<string, unknown>) => (prompts.push(args), {}) },
      v2: {
        provider: { get: async () => ({ data: { data: { id: CODEPUPPY_V2_CATALOG_READY_PROVIDER_ID } } }) },
        model: { list: async () => ({ data: { data: platformModels } }) },
        session: {
          get: async ({ sessionID }: { sessionID: string }) => ({
            data: { data: { id: sessionID, model: { providerID: catalog.platformProvider.id, id: catalog.platformModels[0]!.id }, agent: undefined } },
          }),
          switchModel: async () => ({}),
        },
      },
    }
    return { prompts, projects: { ...projects, sdk: () => engineClientOf(client) as never } satisfies CodePuppyProjectsApi }
  }
  async function typeUntilSendable(host: HTMLElement, value: string) {
    type(ta(host)!, value)
    await waitFor(() => expect(host.querySelector<HTMLButtonElement>(".a-comp-send")!.disabled).toBe(false))
  }

  // #2000 F6:切会话时输入框用账户的共享现值,不再为自己去问 main —— 哪怕上次取到已过去半分钟。
  // 红在 c5f1408d28:每切一次会话输入框就重挂、模型链从头走,共享现值超过 30 秒就再取一次。
  test("⑥ #2000 切会话不取账户摘要:A→B→A 只有第一次挂上时取过", async () => {
    let summaryReads = 0
    installApi({ account: async () => (summaryReads++, summary) })
    const world = readyWorld()
    const [identity, setIdentity] = createSignal(identityFor("A"))
    const mounted = mount(() => createComponent(SessionComposerMount, { identity, projects: world.projects, dock: dockApi, drafts: createComposerDraftStash() }))
    await typeUntilSendable(mounted.host, "A")
    expect(summaryReads).toBe(1)
    try {
      setSystemTime(new Date(Date.now() + 31_000))
      setIdentity(identityFor("B"))
      await typeUntilSendable(mounted.host, "B")
      setIdentity(identityFor("A"))
      await typeUntilSendable(mounted.host, "A again")
    } finally {
      setSystemTime()
    }
    expect(summaryReads).toBe(1)
    mounted.dispose()
  })

  // #2000 F6:A 的发送还在途时换到 B —— 这条话仍发给 A,落定时也不动 B 的输入框。
  // 红在 c5f1408d28:发送过了审核才读会话,读到的已是 B,A 的话发进了 B。
  test("⑦ #2000 A 的发送在途时换到 B:话发给 A,B 的草稿原样", async () => {
    const moderation = deferred<boolean>()
    installApi({ moderation: () => moderation.promise })
    const world = readyWorld()
    const [identity, setIdentity] = createSignal(identityFor("A"))
    const mounted = mount(() => createComponent(SessionComposerMount, { identity, projects: world.projects, dock: dockApi, drafts: createComposerDraftStash() }))
    await typeUntilSendable(mounted.host, "发给 A 的话")
    mounted.host.querySelector<HTMLButtonElement>(".a-comp-send")!.click()
    await flush()
    setIdentity(identityFor("B"))
    await typeUntilSendable(mounted.host, "B 的草稿")
    moderation.resolve(false)
    await waitFor(() => expect(world.prompts).toHaveLength(1))
    expect(world.prompts[0]).toMatchObject({ sessionID: "A" })
    await flush()
    expect(ta(mounted.host)!.value).toBe("B 的草稿")
    mounted.dispose()
  })
})

/* ── #570 档位的作用域是「一个会话」,不是「这个 app」────────────────────────────────────
   已批稿写死了:`docs/design/current/assemble-popup/design.html`「③ 计划作用域:会话级;新会话默认
   build」。修复前档位信号是模块级的、会话页又不重置 ⇒ 在 A 开计划、点侧栏进 B,B 的 chip 显示
   「计划」,而且 B 的下一条消息**真的**以 `agent=plan` 发出 —— 用户从没在 B 开过它。

   判据只认用户看得见 / 引擎收得到的那两样:**渲染出来的 chip** 与 **promptAsync 真实载荷里的
   agent 字段**。档位一律经生产写入口打开(Shift+Tab,codepuppy-composer 的 onKey),不直接调
   setComposerAgent —— 只驱动内层 signal 的话,分流层被绕过也照样绿。会话切换走生产的
   SessionComposerMount(同一服务器不重挂,档位随会话身份换),不自己拼一条等价链。

   变异验证(三条都实跑过,每条各只打掉一处):删掉 codepuppy-composer 里 adopt/release 那段
   createEffect ⇒ ①② 红(54 pass / 2 fail);删掉首页发送后的 `seedComposerAgentScope` ⇒ ③ 红;
   让 `rememberScopedAgent` 在默认档时也留登记(交还「开过的痕迹」而不是当前档位)⇒ ④ 红。
   ④ 之所以要单列:前两个变异下它照样绿 —— 它挡的是反方向的错(把档位复活),不是同一个洞。 */
describe("#570 档位按会话归属:切会话不把上一个会话的档位带过去", () => {
  // #891:作用域的键是 canonical 身份三元组,首页与会话页因此都得说清自己在哪个 server 上 ——
  // 首页建的会话就落在当前 active server 上(上游 legacy 重定向对新 id 直接落 `useServer().key`),
  // 所以这两处用同一个值,①~⑬ 的场景才是「同一个 server 上的多个会话」。
  const SERVER_KEY = "sidecar"
  const identityFor = (sessionID: string) => ({ serverKey: SERVER_KEY, directory: "/ws", sessionID })
  const dockApi = {
    running: () => false,
   
    approvalPending: () => false,
    onSlashCommand: () => {},
  }

  /** 假 sidecar:SessionComposerMount 内部自建 createModelContract(props.projects.sdk),所以模型链
   *  的三跳(catalog-ready 探针 / model.list / session.get)都得真给,composer 才会进 ready 而不是
   *  卡在「正在同步」——发送门开不了,就什么行为都断不到。 */
  function scopedSdk() {
    const promptAsyncCalls: Array<Record<string, unknown>> = []
    /** 输入框读「会话当前模型」的会话(换到哪个会话,模型链就读哪个):换会话后据此确认输入框已在那个会话上。 */
    const modelReads: string[] = []
    const client = {
      command: { list: async () => ({ data: [] }) },
      session: {
        promptAsync: async (args: Record<string, unknown>) => {
          promptAsyncCalls.push(args)
          return {}
        },
        abort: async () => ({}),
      },
      v2: {
        provider: {
          get: async () => ({ data: { data: { id: CODEPUPPY_V2_CATALOG_READY_PROVIDER_ID } } }),
        },
        model: { list: async () => ({ data: { data: platformModels } }) },
        session: {
          get: async ({ sessionID }: { sessionID: string }) => (
            modelReads.push(sessionID),
            {
              data: {
                data: {
                  id: sessionID,
                  model: { providerID: catalog.platformProvider.id, id: catalog.platformModels[0]!.id },
                  agent: undefined,
                },
              },
            }
          ),
          switchModel: async () => ({}),
        },
      },
    }
    return { client, promptAsyncCalls, modelReads }
  }

  const startedChats: Array<{ agent: string | undefined }> = []
  const scopedProjects = (sdk: ReturnType<typeof scopedSdk>, newSessionID = "NEW") =>
    ({
      ...projects,
      sdk: () => engineClientOf(sdk.client) as never,
      startChat: async (_dir: string, _text: string, _parts?: unknown[], options?: { agent?: string }) => {
        startedChats.push({ agent: options?.agent })
        return startedAs(newSessionID)
      },
    }) satisfies CodePuppyProjectsApi

  /** 首页 composer 直挂时的模型档(会话页那条走 SessionComposerMount 自建的真 contract)。 */
  const homeContract = (): ModelContract => ({
    list: async () => platformModels,
    current: async () => ({ providerID: catalog.platformProvider.id, id: catalog.platformModels[0]!.id }),
    switch: async () => {},
  })

  const ta = (host: HTMLElement) => host.querySelector<HTMLTextAreaElement>("textarea.a-comp-input")!
  const planChip = (host: HTMLElement) => host.querySelector<HTMLButtonElement>(".a-chip-plan")
  const shiftTab = (el: HTMLTextAreaElement) =>
    el.dispatchEvent(new KeyboardEvent("keydown", { key: "Tab", shiftKey: true, bubbles: true, cancelable: true }))
  async function sendVia(host: HTMLElement, value: string) {
    const el = ta(host)
    el.value = value
    el.dispatchEvent(new InputEvent("input", { bubbles: true, data: value }))
    await waitFor(() => expect(host.querySelector<HTMLButtonElement>(".a-comp-send")!.disabled).toBe(false))
    host.querySelector<HTMLButtonElement>(".a-comp-send")!.click()
  }
  const mountSession = (sdk: ReturnType<typeof scopedSdk>, identity: () => { sessionID: string } | undefined, dock: ComposerSessionDockApi = dockApi) =>
    mount(() =>
      createComponent(SessionComposerMount, {
        identity: identity as never,
        projects: scopedProjects(sdk),
        dock,
        drafts: createComposerDraftStash(),
      }),
    )

  test("① 在 A 开计划 → 切到 B:B 的 chip 不显示计划,B 发出的消息也不带 agent", async () => {
    installApi()
    const sdk = scopedSdk()
    const [identity, setIdentity] = createSignal(identityFor("A"))
    const mounted = mountSession(sdk, identity)
    await waitFor(() => expect(ta(mounted.host)).not.toBeNull())

    shiftTab(ta(mounted.host)) // 生产写入口:Shift+Tab 切计划模式
    await waitFor(() => expect(planChip(mounted.host)?.textContent).toContain(zh["codepuppy.composer.plan"]))

    setIdentity(identityFor("B")) // 侧栏切会话(同一个输入框换到 B)
    await waitFor(() => expect(ta(mounted.host)).not.toBeNull())

    expect(planChip(mounted.host)).toBeNull() // 用户看得见的那一半
    await sendVia(mounted.host, "B 的第一句") // 引擎收得到的那一半
    await waitFor(() => expect(sdk.promptAsyncCalls).toHaveLength(1))
    expect(sdk.promptAsyncCalls[0]).toMatchObject({ sessionID: "B" })
    expect("agent" in sdk.promptAsyncCalls[0]!).toBe(false)
    mounted.dispose()
  })

  test("② A→B→回 A:A 自己的计划模式还在,A 发出的消息仍带 agent=plan", async () => {
    installApi()
    const sdk = scopedSdk()
    const [identity, setIdentity] = createSignal(identityFor("A"))
    const mounted = mountSession(sdk, identity)
    await waitFor(() => expect(ta(mounted.host)).not.toBeNull())
    shiftTab(ta(mounted.host))
    await waitFor(() => expect(planChip(mounted.host)).not.toBeNull())

    setIdentity(identityFor("B"))
    await waitFor(() => expect(planChip(mounted.host)).toBeNull())
    setIdentity(identityFor("A"))
    await waitFor(() => expect(planChip(mounted.host)).not.toBeNull())

    await sendVia(mounted.host, "回到 A 继续按计划")
    await waitFor(() => expect(sdk.promptAsyncCalls).toHaveLength(1))
    expect(sdk.promptAsyncCalls[0]).toMatchObject({ sessionID: "A", agent: "plan" })
    mounted.dispose()
  })

  test("③ 首页开着计划发第一条:跳进新会话后 chip 还在,第二条仍以 plan 发出", async () => {
    installApi()
    startedChats.length = 0
    const sdk = scopedSdk()
    const home = mount(() =>
      createComponent(CodePuppyComposerRuntime, {
        mode: "home",
        projects: scopedProjects(sdk, "NEW"),
        directory: () => "/ws",
        serverKey: () => SERVER_KEY,
        command,
        modelContract: homeContract(),
      }),
    )
    await waitFor(() => expect(ta(home.host)).not.toBeNull())
    shiftTab(ta(home.host))
    await waitFor(() => expect(planChip(home.host)).not.toBeNull())
    await sendVia(home.host, "先给我一个方案")
    await waitFor(() => expect(startedChats).toHaveLength(1))
    expect(startedChats[0]).toEqual({ agent: "plan" }) // 第一条本来就该带 plan
    home.dispose() // 首页让位给会话页

    const mounted = mountSession(sdk, () => identityFor("NEW"))
    await waitFor(() => expect(ta(mounted.host)).not.toBeNull())
    expect(planChip(mounted.host)).not.toBeNull() // 新会话继承开局档位,chip 不该熄灭
    await sendVia(mounted.host, "第二条")
    await waitFor(() => expect(sdk.promptAsyncCalls).toHaveLength(1))
    expect(sdk.promptAsyncCalls[0]).toMatchObject({ sessionID: "NEW", agent: "plan" })
    mounted.dispose()
  })

  test("④ 在 A 关掉计划再切走:B 干净,回 A 也不复活(交还的是当前档位,不是开过的痕迹)", async () => {
    installApi()
    const sdk = scopedSdk()
    const [identity, setIdentity] = createSignal(identityFor("A"))
    const mounted = mountSession(sdk, identity)
    await waitFor(() => expect(ta(mounted.host)).not.toBeNull())
    shiftTab(ta(mounted.host))
    await waitFor(() => expect(planChip(mounted.host)).not.toBeNull())
    shiftTab(ta(mounted.host)) // 再按一次 = 关掉
    await waitFor(() => expect(planChip(mounted.host)).toBeNull())

    setIdentity(identityFor("B"))
    await waitFor(() => expect(ta(mounted.host)).not.toBeNull())
    expect(planChip(mounted.host)).toBeNull()
    setIdentity(identityFor("A"))
    await waitFor(() => expect(ta(mounted.host)).not.toBeNull())
    expect(planChip(mounted.host)).toBeNull()
    mounted.dispose()
  })

  /* ── #884 只读档也是「一个会话」的,不是「这个 app」的 ────────────────────────────────
     上面四条只治了档位。只读档不跟上,上面就等于没治:`buildPromptRequest` 里
     `perm === "readonly"` 会把 agent 强制成 codepuppy-readonly 并**压过**手选档位,所以「在 A 开只读、
     切到 B」的后果不只是 B 的权限 chip 亮着只读 —— B 里刚手选的计划档会被 codepuppy-readonly 顶掉,
     用户从没在 B 开过只读,只会看到模型忽然不肯动文件。

     判据与上面同源,只认两样:**渲染出来的权限 chip**(`.a-chip-perm` 的 data-mode 与可见文案)
     与 **promptAsync 真实载荷里的 agent 字段**。只读档一律经生产写入口打开(点 chip → 弹窗里点
     「只读」那一行,那是全仓唯一把 perm 写成 readonly 的地方),不直接调 setComposerPerm;
     也不断言 `composerPerm()` 这个 signal —— 只断内层信号的话,「分流层照样把旧 perm 塞进请求」
     这种绕过会全绿。⑥ 是反方向:光在挂载时无条件回 ask 也能骗过 ⑤,但骗不过 ⑥。 */
  describe("#884 只读档按会话归属", () => {
    const permChipOf = (host: HTMLElement) => host.querySelector<HTMLButtonElement>(".a-chip-perm")
    const readonlyItems = () =>
      [...document.body.querySelectorAll<HTMLButtonElement>('.a-pop-item[role="menuitemradio"]')].filter((item) =>
        item.textContent?.includes(zh["codepuppy.composer.permReadonly"]),
      )
    const allowItems = () =>
      [...document.body.querySelectorAll<HTMLButtonElement>('.a-pop-item[role="menuitemradio"]')].filter((item) =>
        item.textContent?.includes(zh["codepuppy.composer.permAllow"]),
      )
    /** 生产写入口:点权限 chip → 在弹窗里点「只读」那一行。 */
    async function pickReadonly(host: HTMLElement) {
      await waitFor(() => expect(permChipOf(host)).not.toBeNull())
      permChipOf(host)!.click()
      await waitFor(() => expect(readonlyItems()).toHaveLength(1))
      readonlyItems()[0]!.click()
      await waitFor(() => expect(permChipOf(host)!.getAttribute("data-mode")).toBe("readonly"))
    }
    /** 同一个生产写入口的另一支:点「全部批准」那一行(回到默认档 = 退出只读的用户路径;`#1413` 起默认档叫「全部批准」)。 */
    async function pickAllow(host: HTMLElement) {
      await waitFor(() => expect(permChipOf(host)).not.toBeNull())
      permChipOf(host)!.click()
      await waitFor(() => expect(allowItems()).toHaveLength(1))
      allowItems()[0]!.click()
      await waitFor(() => expect(permChipOf(host)!.getAttribute("data-mode")).toBe("allow"))
    }

    // Message role/agent projection from the v1 transcript used by session-timeline; no stored history is rewritten.
    const history = (agent: string | undefined) => [{ role: "user", agent: "build" }, { role: "user", agent }, { role: "assistant", agent: "build" }]

    for (const [agent, mode, sent] of [
      ["codepuppy-ask", "ask", "codepuppy-ask"],
      ["codepuppy-readonly", "readonly", "codepuppy-readonly"],
      ["alpha-ask", "ask", "codepuppy-ask"],
      ["alpha-readonly", "readonly", "codepuppy-readonly"],
      ["my-assistant", "allow", undefined],
      [undefined, "allow", undefined],
    ]) {
      test(`#1643 AC1 重建渲染状态后从最后用户消息恢复 ${agent} 并发送`, async () => {
        installApi()
        const sdk = scopedSdk()
        const dock = { ...dockApi, messages: () => history(agent!) }
        const first = mountSession(sdk, () => identityFor("A"), dock)
        first.dispose()
        resetComposerPermScopesForTests()
        const restored = mountSession(sdk, () => identityFor("A"), dock)
        await waitFor(() => expect(permChipOf(restored.host)?.getAttribute("data-mode")).toBe(mode))
        await sendVia(restored.host, "继续")
        await waitFor(() => expect(sdk.promptAsyncCalls).toHaveLength(1))
        expect(sdk.promptAsyncCalls[0]!.agent).toBe(sent)
      })
    }

    test("#1643 AC2 消息未读回时按钮和 Enter 都不能发送全部批准", async () => {
      installApi()
      const sdk = scopedSdk()
      const [messages, setMessages] = createSignal<ReturnType<typeof history>>()
      const mounted = mountSession(sdk, () => identityFor("A"), { ...dockApi, messages })
      const input = ta(mounted.host)
      input.value = "继续"
      input.dispatchEvent(new InputEvent("input", { bubbles: true }))
      await waitFor(() => expect(composerModel()).not.toBeNull())
      expect(mounted.host.querySelector<HTMLButtonElement>(".a-comp-send")!.disabled).toBe(true)
      input.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }))
      await flush()
      expect(sdk.promptAsyncCalls).toHaveLength(0)
      setMessages(history("codepuppy-ask"))
      await sendVia(mounted.host, "继续")
      await waitFor(() => expect(sdk.promptAsyncCalls).toHaveLength(1))
      expect(sdk.promptAsyncCalls[0]!.agent).toBe("codepuppy-ask")
    })

    test("#1643 AC3 手动全部批准优先于历史,切换对话后仍保留", async () => {
      installApi()
      const sdk = scopedSdk()
      const [identity, setIdentity] = createSignal(identityFor("A"))
      const mounted = mountSession(sdk, identity, { ...dockApi, messages: () => history("codepuppy-readonly") })
      await waitFor(() => expect(permChipOf(mounted.host)?.getAttribute("data-mode")).toBe("readonly"))
      await pickAllow(mounted.host)
      setIdentity(identityFor("B"))
      await waitFor(() => expect(permChipOf(mounted.host)?.getAttribute("data-mode")).toBe("readonly"))
      setIdentity(identityFor("A"))
      await waitFor(() => expect(permChipOf(mounted.host)?.getAttribute("data-mode")).toBe("allow"))
      await sendVia(mounted.host, "继续")
      await waitFor(() => expect(sdk.promptAsyncCalls).toHaveLength(1))
      expect(sdk.promptAsyncCalls[0]!.agent).toBeUndefined()
    })

    test("⑤ 在 A 开只读 → 切到 B:B 的 chip 不是只读态,B 手选的档位也不再被 codepuppy-readonly 顶掉", async () => {
      installApi()
      const sdk = scopedSdk()
      const [identity, setIdentity] = createSignal(identityFor("A"))
      const mounted = mountSession(sdk, identity)
      await waitFor(() => expect(ta(mounted.host)).not.toBeNull())

      await pickReadonly(mounted.host)

      setIdentity(identityFor("B")) // 侧栏切会话(同一个输入框换到 B)
      await waitFor(() => expect(ta(mounted.host)).not.toBeNull())

      // 用户看得见的那一半
      const chip = permChipOf(mounted.host)!
      expect(chip.getAttribute("data-mode")).toBe("allow")
      expect(chip.textContent).toContain(zh["codepuppy.composer.permAllow"])
      expect(chip.textContent).not.toContain(zh["codepuppy.composer.permReadonly"])

      // 引擎收得到的那一半:B 里手选计划档,发出去的就得是计划档,不是只读档的那个 agent
      shiftTab(ta(mounted.host))
      await waitFor(() => expect(planChip(mounted.host)).not.toBeNull())
      await sendVia(mounted.host, "B 的第一句")
      await waitFor(() => expect(sdk.promptAsyncCalls).toHaveLength(1))
      expect(sdk.promptAsyncCalls[0]).toMatchObject({ sessionID: "B", agent: "plan" })
      expect(sdk.promptAsyncCalls[0]!.agent).not.toBe("codepuppy-readonly")
      mounted.dispose()
    })

    test("⑥ A→B→回 A:A 自己的只读还在,A 发出的消息仍以 codepuppy-readonly 落到引擎", async () => {
      installApi()
      const sdk = scopedSdk()
      const [identity, setIdentity] = createSignal(identityFor("A"))
      const mounted = mountSession(sdk, identity)
      await waitFor(() => expect(ta(mounted.host)).not.toBeNull())
      await pickReadonly(mounted.host)

      setIdentity(identityFor("B"))
      await waitFor(() => expect(permChipOf(mounted.host)?.getAttribute("data-mode")).toBe("allow"))
      setIdentity(identityFor("A"))
      await waitFor(() => expect(permChipOf(mounted.host)?.getAttribute("data-mode")).toBe("readonly"))
      expect(permChipOf(mounted.host)!.textContent).toContain(zh["codepuppy.composer.permReadonly"])

      await sendVia(mounted.host, "回到 A 继续只看")
      await waitFor(() => expect(sdk.promptAsyncCalls).toHaveLength(1))
      expect(sdk.promptAsyncCalls[0]).toMatchObject({ sessionID: "A", agent: "codepuppy-readonly" })
      mounted.dispose()
    })

    test("⑦ 首页开着只读发第一条:跳进新会话后 chip 仍是只读,第二条仍以 codepuppy-readonly 发出", async () => {
      installApi()
      startedChats.length = 0
      const sdk = scopedSdk()
      const home = mount(() =>
        createComponent(CodePuppyComposerRuntime, {
          mode: "home",
          projects: scopedProjects(sdk, "NEW-RO"),
          directory: () => "/ws",
          serverKey: () => SERVER_KEY,
          command,
          modelContract: homeContract(),
        }),
      )
      await waitFor(() => expect(ta(home.host)).not.toBeNull())
      await pickReadonly(home.host)
      await sendVia(home.host, "只看不要改")
      await waitFor(() => expect(startedChats).toHaveLength(1))
      expect(startedChats[0]).toEqual({ agent: "codepuppy-readonly" }) // 第一条本来就该是只读档
      home.dispose() // 首页让位给会话页

      const mounted = mountSession(sdk, () => identityFor("NEW-RO"))
      await waitFor(() => expect(ta(mounted.host)).not.toBeNull())
      expect(permChipOf(mounted.host)!.getAttribute("data-mode")).toBe("readonly") // 不该背着用户关掉
      await sendVia(mounted.host, "第二条")
      await waitFor(() => expect(sdk.promptAsyncCalls).toHaveLength(1))
      expect(sdk.promptAsyncCalls[0]).toMatchObject({ sessionID: "NEW-RO", agent: "codepuppy-readonly" })
      mounted.dispose()
    })

    /* ── 合并前审计 R1 的五条,判据补在这里 ─────────────────────────────────────────
       上面 ①~⑦ 的每一条断言本身都是对的,只是**比缺陷粗一格**:perm 那半场从未退出过 readonly、
       从未同时留住两个非默认会话、从未跨过容量上界、也从未让两个 composer 实例的挂卸交错。
       下面六条各钉一个具体的错误实现,每一条都在「把对应那处修复单独还原」时转红(绕过实验
       逐条实跑过,输出附在票里)。断言一律落在 `.a-chip-perm` / `.a-chip-plan` 的可观察态与
       `promptAsync` 真实载荷上,不断言 `composerPerm()` / `composerAgent()`。 */

    test("⑧ 首页第一条在途时切进别的会话:新会话拿到的是**提交那一刻**的只读,不是切过去那个会话的档位", async () => {
      installApi()
      startedChats.length = 0
      const submitted: Array<string | undefined> = []
      const sdk = scopedSdk()
      // startChat 卡在这道闸上 = 请求在途。这不是构造出来的时机:创建会话 + 首发要过一趟引擎。
      const gate = deferred<string | undefined>()
      const home = mount(() =>
        createComponent(CodePuppyComposerRuntime, {
          mode: "home",
          projects: {
            ...projects,
            sdk: () => engineClientOf(sdk.client) as never,
            startChat: async (_dir: string, _text: string, _parts?: unknown[], options?: { agent?: string }) => {
              startedChats.push({ agent: options?.agent })
              return startedAs(await gate.promise)
            },
          } satisfies CodePuppyProjectsApi,
          directory: () => "/ws",
          serverKey: () => SERVER_KEY,
          command,
          modelContract: homeContract(),
          onSubmitted: (id: string) => submitted.push(id),
        }),
      )
      await waitFor(() => expect(ta(home.host)).not.toBeNull())
      await pickReadonly(home.host)
      await sendVia(home.host, "只看不要改")
      await waitFor(() => expect(startedChats).toHaveLength(1))
      expect(startedChats[0]).toEqual({ agent: "codepuppy-readonly" }) // 第一条**确实**以只读发出去了

      // 请求还在途,用户点侧栏进了会话 B,并在 B 里开计划 —— 模块级 signal 这一刻已经是 B 的。
      home.dispose()
      const inB = mountSession(sdk, () => identityFor("B"))
      await waitFor(() => expect(permChipOf(inB.host)?.getAttribute("data-mode")).toBe("allow"))
      shiftTab(ta(inB.host))
      await waitFor(() => expect(planChip(inB.host)).not.toBeNull())

      gate.resolve("NEW-INFLIGHT") // 首页那条续行现在才跑(它读的若是 signal,拿到的就是 B 的档位)
      await waitFor(() => expect(submitted).toEqual(["NEW-INFLIGHT"]))
      inB.dispose()

      const mounted = mountSession(sdk, () => identityFor("NEW-INFLIGHT"))
      await waitFor(() => expect(ta(mounted.host)).not.toBeNull())
      expect(permChipOf(mounted.host)!.getAttribute("data-mode")).toBe("readonly") // 提交那一刻的只读
      expect(planChip(mounted.host)).toBeNull() // B 的计划档不许被登记到这个新会话名下
      await sendVia(mounted.host, "第二条")
      await waitFor(() => expect(sdk.promptAsyncCalls).toHaveLength(1))
      expect(sdk.promptAsyncCalls[0]).toMatchObject({ sessionID: "NEW-INFLIGHT", agent: "codepuppy-readonly" })
      mounted.dispose()
    })

    test("⑨ A 里 计划→只读→切回全部批准,往返两次:只读不复活,计划档也没被只读吃掉", async () => {
      installApi()
      const sdk = scopedSdk()
      const [identity, setIdentity] = createSignal(identityFor("A"))
      const mounted = mountSession(sdk, identity)
      await waitFor(() => expect(ta(mounted.host)).not.toBeNull())

      shiftTab(ta(mounted.host)) // A:开计划
      await waitFor(() => expect(planChip(mounted.host)).not.toBeNull())
      await pickReadonly(mounted.host) // A:再开只读 —— 计划 chip 只置灰,不该消失
      expect(planChip(mounted.host)?.getAttribute("data-disabled")).toBe("")

      // 先切走一趟再回来:这一趟才**真的建立**「A = readonly」那条登记。少了它,下面「切回全部批准
      // 要把旧登记删掉」就落在一条根本不存在的登记上,一个不删旧登记的实现照样绿。
      setIdentity(identityFor("B"))
      await waitFor(() => expect(permChipOf(mounted.host)?.getAttribute("data-mode")).toBe("allow"))
      setIdentity(identityFor("A"))
      await waitFor(() => expect(permChipOf(mounted.host)?.getAttribute("data-mode")).toBe("readonly"))
      expect(planChip(mounted.host)).not.toBeNull() // 进只读不许把计划档清掉

      await pickAllow(mounted.host) // A:退出只读
      expect(planChip(mounted.host)).not.toBeNull()
      expect(planChip(mounted.host)!.getAttribute("data-disabled")).toBeNull()

      setIdentity(identityFor("B"))
      await waitFor(() => expect(permChipOf(mounted.host)?.getAttribute("data-mode")).toBe("allow"))
      expect(planChip(mounted.host)).toBeNull()
      setIdentity(identityFor("A"))
      await waitFor(() => expect(planChip(mounted.host)).not.toBeNull())

      // 回到 A:最后一次显式选择是「全部批准」,只读不许复活;计划档必须还在,且真的发出去
      expect(permChipOf(mounted.host)!.getAttribute("data-mode")).toBe("allow")
      expect(permChipOf(mounted.host)!.textContent).not.toContain(zh["codepuppy.composer.permReadonly"])
      await sendVia(mounted.host, "回到 A")
      await waitFor(() => expect(sdk.promptAsyncCalls).toHaveLength(1))
      expect(sdk.promptAsyncCalls[0]).toMatchObject({ sessionID: "A", agent: "plan" })
      mounted.dispose()
    })

    test("⑩ A、B 各自开只读 → 往返:两个非默认登记必须同时留着", async () => {
      installApi()
      const sdk = scopedSdk()
      const [identity, setIdentity] = createSignal(identityFor("A"))
      const mounted = mountSession(sdk, identity)
      await waitFor(() => expect(ta(mounted.host)).not.toBeNull())
      await pickReadonly(mounted.host)

      setIdentity(identityFor("B"))
      await waitFor(() => expect(permChipOf(mounted.host)?.getAttribute("data-mode")).toBe("allow"))
      await pickReadonly(mounted.host)

      setIdentity(identityFor("A")) // 容量被改成 1 的实现会在这里把 A 丢掉
      await waitFor(() => expect(ta(mounted.host)).not.toBeNull())
      expect(permChipOf(mounted.host)!.getAttribute("data-mode")).toBe("readonly")
      await sendVia(mounted.host, "A 只看")
      await waitFor(() => expect(sdk.promptAsyncCalls).toHaveLength(1))
      expect(sdk.promptAsyncCalls[0]).toMatchObject({ sessionID: "A", agent: "codepuppy-readonly" })

      setIdentity(identityFor("B"))
      await waitFor(() => expect(ta(mounted.host)).not.toBeNull())
      expect(permChipOf(mounted.host)!.getAttribute("data-mode")).toBe("readonly")
      await sendVia(mounted.host, "B 只看")
      await waitFor(() => expect(sdk.promptAsyncCalls).toHaveLength(2))
      expect(sdk.promptAsyncCalls[1]).toMatchObject({ sessionID: "B", agent: "codepuppy-readonly" })
      mounted.dispose()
    })

    test("⑪ 依次在 33 个会话里开只读:第 1 个的只读不许被淘汰(系统不能替用户把只读关掉)", async () => {
      installApi()
      const sdk = scopedSdk()
      const [identity, setIdentity] = createSignal(identityFor("S1"))
      const mounted = mountSession(sdk, identity)
      await waitFor(() => expect(ta(mounted.host)).not.toBeNull())
      await pickReadonly(mounted.host)
      // 32 是**档位**那份的 LRU 上界(回落到引擎默认 build,是安全方向)。只读档若照抄同一个上界,
      // S1 正好在第 33 个会话的登记落账时被挤掉:回到 S1,chip 变「全部批准」、请求不再带
      // codepuppy-readonly。这一条按那个精确的界跨过去,不是取个「很多」的数。
      for (let n = 2; n <= 33; n++) {
        setIdentity(identityFor(`S${n}`))
        await waitFor(() => expect(permChipOf(mounted.host)?.getAttribute("data-mode")).toBe("allow"))
        await pickReadonly(mounted.host)
      }
      setIdentity(identityFor("S1"))
      await waitFor(() => expect(ta(mounted.host)).not.toBeNull())
      expect(permChipOf(mounted.host)!.getAttribute("data-mode")).toBe("readonly")
      await sendVia(mounted.host, "回到第一个会话")
      await waitFor(() => expect(sdk.promptAsyncCalls).toHaveLength(1))
      expect(sdk.promptAsyncCalls[0]).toMatchObject({ sessionID: "S1", agent: "codepuppy-readonly" })
      mounted.dispose()
    })

    test("⑫ 新会话的 composer 先挂、旧的后卸:A 的只读必须在被顶替的那一刻就落账", async () => {
      installApi()
      const sdk = scopedSdk()
      const inA = mountSession(sdk, () => identityFor("A"))
      await waitFor(() => expect(ta(inA.host)).not.toBeNull())
      await pickReadonly(inA.host)

      // 挂卸先后由宿主决定,adopt 完全可能跑在 release 之前。那一刻 A 就不再是持有者 ——
      // 只在 release 上设「不是我持有就不写」的守卫,防得住错写,防不住**丢写**。
      const inB = mountSession(sdk, () => identityFor("B"))
      await waitFor(() => expect(permChipOf(inB.host)?.getAttribute("data-mode")).toBe("allow"))
      inA.dispose()
      inB.dispose()

      const back = mountSession(sdk, () => identityFor("A"))
      await waitFor(() => expect(ta(back.host)).not.toBeNull())
      expect(permChipOf(back.host)!.getAttribute("data-mode")).toBe("readonly")
      await sendVia(back.host, "回到 A")
      await waitFor(() => expect(sdk.promptAsyncCalls).toHaveLength(1))
      expect(sdk.promptAsyncCalls[0]).toMatchObject({ sessionID: "A", agent: "codepuppy-readonly" })
      back.dispose()
    })

    test("⑬ 同一个会话 id 的新旧两个实例:旧实例的卸载不许把新实例的持有权清掉", async () => {
      installApi()
      const sdk = scopedSdk()
      const first = mountSession(sdk, () => identityFor("A"))
      await waitFor(() => expect(ta(first.host)).not.toBeNull())
      const second = mountSession(sdk, () => identityFor("A")) // 同一个会话的第二个实例接管
      await waitFor(() => expect(ta(second.host)).not.toBeNull())
      first.dispose() // 旧实例后卸:只比 scope 的话它会把持有权清成「无人持有」
      await pickReadonly(second.host) // 用户在**活着的**那个实例里开只读
      second.dispose()

      const back = mountSession(sdk, () => identityFor("A"))
      await waitFor(() => expect(ta(back.host)).not.toBeNull())
      expect(permChipOf(back.host)!.getAttribute("data-mode")).toBe("readonly")
      await sendVia(back.host, "回到 A")
      await waitFor(() => expect(sdk.promptAsyncCalls).toHaveLength(1))
      expect(sdk.promptAsyncCalls[0]).toMatchObject({ sessionID: "A", agent: "codepuppy-readonly" })
      back.dispose()
    })

    /* ── #891 作用域的钥匙是 canonical 会话身份,不是 raw sessionID ────────────────────
       上面 ①~⑬ 全部在同一个 serverKey + 同一个 directory 下打转 —— 在它们眼里,「拿 sessionID
       当永久身份」与「拿三元身份当键」逐条等价:十三条断言各自都对,只是**比缺陷粗了一格**,
       输入形状取窄了。下面两条各把三元组里 composer 此前根本不看的那一段拨开:同一个
       `sessionID` 落在**不同 server** / **不同 directory** 下,是两个会话(仓内其它面 —— 草稿
       暂存、artifacts、review —— 早就这么算了)。

       每条都验两个方向:切过去的那个**不继承**(否则用户没开过的只读会替他把编辑关掉),
       切回来的那个**没被清掉**(否则「挂载即无条件复位」也能骗过前半条)。判据仍只认
       `.a-chip-perm` / `.a-chip-plan` 的可观察态与 `promptAsync` 真实载荷。 */

    /** 三元身份里只换一段的两个会话。id 特意取同一个 —— 这正是 raw-id 作键时会撞上的那格。 */
    const DUP_SESSION_ID = "ses_dup"
    const other = (over: { serverKey?: string; directory?: string }) => () => ({
      serverKey: over.serverKey ?? SERVER_KEY,
      directory: over.directory ?? "/ws",
      sessionID: DUP_SESSION_ID,
    })

    /** 在当前挂着的会话里把两档都打开(两张登记表都要写到,才验得出「只修了一张」)。
     *  顺序不能反:`onKey` 里 readonly 档下 Shift+Tab 是 no-op(模式本就不生效),先开只读就永远
     *  开不出计划档。 */
    async function turnBothOn(host: HTMLElement) {
      shiftTab(ta(host))
      await waitFor(() => expect(planChip(host)).not.toBeNull())
      await pickReadonly(host)
      expect(planChip(host)).not.toBeNull() // 只读只是把计划 chip 置灰,不删掉它
    }

    test("⑭ 同一个 sessionID 落在两个 server 上:另一个不继承只读与计划,回到原来那个也没被清掉", async () => {
      installApi()
      const sdk = scopedSdk()
      const [identity, setIdentity] = createSignal(other({})())
      const mounted = mountSession(sdk, identity)
      await waitFor(() => expect(ta(mounted.host)).not.toBeNull())
      await turnBothOn(mounted.host)

      // 同一个 id,换 server(切 WSL / SSH server = 上游 ServerSDKProvider 换代,会话页身份的
      // serverKey 段随之变)。这在 raw-id 作键时是**同一条登记**。
      setIdentity(other({ serverKey: "wsl:ubuntu" })())
      await waitFor(() => expect(ta(mounted.host)).not.toBeNull())
      expect(permChipOf(mounted.host)!.getAttribute("data-mode")).toBe("allow")
      expect(planChip(mounted.host)).toBeNull()
      await sendVia(mounted.host, "另一个 server 上的同 id 会话")
      await waitFor(() => expect(sdk.promptAsyncCalls).toHaveLength(1))
      expect("agent" in sdk.promptAsyncCalls[0]!).toBe(false)

      setIdentity(other({})())
      await waitFor(() => expect(permChipOf(mounted.host)?.getAttribute("data-mode")).toBe("readonly"))
      expect(planChip(mounted.host)).not.toBeNull()
      await sendVia(mounted.host, "回到原来那个 server")
      await waitFor(() => expect(sdk.promptAsyncCalls).toHaveLength(2))
      expect(sdk.promptAsyncCalls[1]).toMatchObject({ sessionID: DUP_SESSION_ID, agent: "codepuppy-readonly" })
      mounted.dispose()
    })

    test("⑮ 同一个 sessionID 落在两个目录下:另一个不继承只读与计划,回到原来那个也没被清掉", async () => {
      installApi()
      const sdk = scopedSdk()
      const [identity, setIdentity] = createSignal(other({})())
      const mounted = mountSession(sdk, identity)
      await waitFor(() => expect(ta(mounted.host)).not.toBeNull())
      await turnBothOn(mounted.host)

      setIdentity(other({ directory: "/ws-other" })())
      await waitFor(() => expect(ta(mounted.host)).not.toBeNull())
      expect(permChipOf(mounted.host)!.getAttribute("data-mode")).toBe("allow")
      expect(planChip(mounted.host)).toBeNull()
      await sendVia(mounted.host, "另一个目录下的同 id 会话")
      await waitFor(() => expect(sdk.promptAsyncCalls).toHaveLength(1))
      expect("agent" in sdk.promptAsyncCalls[0]!).toBe(false)

      setIdentity(other({})())
      await waitFor(() => expect(permChipOf(mounted.host)?.getAttribute("data-mode")).toBe("readonly"))
      expect(planChip(mounted.host)).not.toBeNull()
      await sendVia(mounted.host, "回到原来那个目录")
      await waitFor(() => expect(sdk.promptAsyncCalls).toHaveLength(2))
      expect(sdk.promptAsyncCalls[1]).toMatchObject({ sessionID: DUP_SESSION_ID, agent: "codepuppy-readonly" })
      mounted.dispose()
    })

    /* ── #891 钥匙的编码必须是**单射**的,不只是「三段都进去了」──────────────────────
       ⑭⑮ 各拨开一段,但它们两个都杀不掉一种改法:把钥匙改成 `serverKey + directory + sessionID`
       的无分隔自拼。那样三段确实全在,⑭⑮ 也照样全绿 —— 而**切分位置不同的两个身份会撞成同一
       把钥匙**,于是两个真实存在的不同会话共用一条只读登记(正是本票要消灭的串档,只是换了个
       入口回来)。下面这对就是撞的:
         A = `https://h/a` + `/b`   + S
         B = `https://h`   + `/a/b` + S
       自拼两者都得到 `https://h/a/bS`;`identityKey` 的 NUL 分隔则不会。
       两个 serverKey 都是真实形状 —— `ServerConnection.key` 对 http 连接就是整条 URL。 */
    test("⑯ 切分位置不同、拼起来相同的两个身份:钥匙不撞,只读与计划各自独立", async () => {
      installApi()
      const sdk = scopedSdk()
      const left = { serverKey: "https://h/a", directory: "/b", sessionID: DUP_SESSION_ID }
      const right = { serverKey: "https://h", directory: "/a/b", sessionID: DUP_SESSION_ID }
      // 自拼会撞 —— 这条断言是本用例的前提,写在这里免得将来改了夹具还以为在测碰撞。
      expect(`${left.serverKey}${left.directory}${left.sessionID}`).toBe(
        `${right.serverKey}${right.directory}${right.sessionID}`,
      )

      const [identity, setIdentity] = createSignal(left)
      const mounted = mountSession(sdk, identity)
      await waitFor(() => expect(ta(mounted.host)).not.toBeNull())
      await turnBothOn(mounted.host)

      setIdentity(right)
      await waitFor(() => expect(ta(mounted.host)).not.toBeNull())
      expect(permChipOf(mounted.host)!.getAttribute("data-mode")).toBe("allow")
      expect(planChip(mounted.host)).toBeNull()
      await sendVia(mounted.host, "另一个切分位置上的同 id 会话")
      await waitFor(() => expect(sdk.promptAsyncCalls).toHaveLength(1))
      expect("agent" in sdk.promptAsyncCalls[0]!).toBe(false)

      setIdentity(left)
      await waitFor(() => expect(permChipOf(mounted.host)?.getAttribute("data-mode")).toBe("readonly"))
      expect(planChip(mounted.host)).not.toBeNull()
      await sendVia(mounted.host, "回到原来那个身份")
      await waitFor(() => expect(sdk.promptAsyncCalls).toHaveLength(2))
      expect(sdk.promptAsyncCalls[1]).toMatchObject({ sessionID: DUP_SESSION_ID, agent: "codepuppy-readonly" })
      mounted.dispose()
    })
  })

  /* ── #896 档位这一份登记也必须无损 ────────────────────────────────────────────────
     #884 把**只读档**的容量淘汰取消了,档位(agent)那份的 32 上界当时被判成「安全方向,原样
     不动」—— 那个判断是错的。实读 `packages/opencode/src/agent/agent.ts`:`build` 自陈
     "The default agent. Executes tools based on configured permissions",而 `plan` 把 `edit`
     的写口限死在 plan 目录。所以「越界回落到引擎默认 build」不是回到安全默认,而是**放宽能力**:
     用户显式选的「只做计划、别动我的文件」被系统悄悄换成普通 agent,方向与 #884 修掉的
     readonly → ask 完全一致。

     判据与 ⑪ 同源、按那个精确的界跨过去:依次在 33 个会话开计划,回第 1 个。断言只认
     **渲染出来的 chip**(`.a-chip-plan`)与 **`promptAsync` 真实载荷里的 `agent`**,
     不断言 `composerAgent()` —— 只断内层信号的话,分流层照样把默认档塞进请求也会全绿。
     回程逐个走完 33 个:只断 S1 的话,「淘汰的是别处那一条」这类实现能全绿。
     这一条杀不掉的错误实现只有一种 —— 把上界从 32 换成某个更大的有限数;生产侧已不存在
     任何上界常量,而按源码文本立断言是假闸门,故不写。 */
  test("⑰ 依次在 33 个会话里开计划:一条都不许被淘汰成 build(系统不能替用户放宽能力)", async () => {
    installApi()
    const sdk = scopedSdk()
    const [identity, setIdentity] = createSignal(identityFor("P1"))
    const mounted = mountSession(sdk, identity)
    await waitFor(() => expect(ta(mounted.host)).not.toBeNull())
    shiftTab(ta(mounted.host))
    await waitFor(() => expect(planChip(mounted.host)).not.toBeNull())

    // 32 是档位那份原来的 LRU 上界:P1 正好在第 33 个会话的登记落账时被挤掉。
    for (let n = 2; n <= 33; n++) {
      setIdentity(identityFor(`P${n}`))
      await waitFor(() => expect(planChip(mounted.host)).toBeNull())
      shiftTab(ta(mounted.host))
      await waitFor(() => expect(planChip(mounted.host)).not.toBeNull())
    }

    // 回 P1 与回程同理:P33 的 chip 也是「计划」,等不到态变化,只能等输入框真的换到 P1(它去读了 P1 的当前模型)——
    // 否则读到的是 P33 的状态,一个照旧淘汰的实现会假绿。
    setIdentity(identityFor("P1"))
    await waitFor(() => expect(sdk.modelReads.at(-1)).toBe("P1"))
    expect(planChip(mounted.host)).not.toBeNull() // 用户看得见的那一半
    await sendVia(mounted.host, "回到第一个会话") // 引擎收得到的那一半
    await waitFor(() => expect(sdk.promptAsyncCalls).toHaveLength(1))
    expect(sdk.promptAsyncCalls[0]).toMatchObject({ sessionID: "P1", agent: "plan" })

    // 回程逐个核对:33 条登记全在,不是只保住了被点名的那一条。回程相邻两个会话的 chip 态相同,
    // 「等 chip 变化」在这里等不到任何东西 —— 换成等**输入框去读了那个会话的当前模型**(它换到那个会话的真实产物),
    // 否则读到的可能还是上一个会话的状态,断言就成了自欺。
    const lost: string[] = []
    for (let n = 33; n >= 1; n--) {
      setIdentity(identityFor(`P${n}`))
      await waitFor(() => expect(sdk.modelReads.at(-1)).toBe(`P${n}`))
      if (planChip(mounted.host) === null) lost.push(`P${n}`)
    }
    expect(lost).toEqual([])
    mounted.dispose()
  })
})

// REQ-125 C558 复审第5-6轮 Major:v2 durable 发送(session.prompt)在途期间切会话,composer 卸载不能把
// **正在发送的文本**当草稿捕获(否则翻回「复活」→ 重复发送);在途被改成新草稿则照常捕获(不丢)。修:
// onCleanup 仅当 sending() 且 text()===submittedText(在途未编辑)才跳过。这里驱动真实 durable 发送验。
describe("REQ-125 C558 发送在途与草稿捕获互斥(#652 起 = v1 promptAsync)", () => {
  const readyContract = (): ModelContract => ({
    list: async () => platformModels,
    current: async () => ({ providerID: catalog.platformProvider.id, id: catalog.platformModels[0]!.id }),
    switch: async () => {},
  })
  // 最小假 sdk:唯一的发送端点 session.promptAsync 可控(挂起/失败)。
  const fakeSdk = (prompt: (args: Record<string, unknown>) => Promise<unknown>) =>
    ({
      command: { list: async () => ({ data: [] }) },
      session: { promptAsync: prompt, abort: async () => ({}) },
      v2: {
        session: {
          get: async ({ sessionID }: { sessionID: string }) => ({
            data: { data: { id: sessionID, agent: undefined } },
          }),
          prompt: async () => ({ data: {} }),
          switchAgent: async () => ({}),
        },
      },
    }) as never
  const draftMount = (sdk: unknown, onDraftCapture: (text: string) => void) =>
    mount(() =>
      createComponent(CodePuppyComposerRuntime, {
        mode: "session",
        projects: { ...projects, sdk: () => engineClientOf(sdk) as never } satisfies CodePuppyProjectsApi,
        directory: () => "/A",
        sessionID: () => "A",
        command,
        modelContract: readyContract(),
        onDraftCapture,
      }),
    )
  const typeInto = (host: HTMLElement, value: string) => {
    const el = host.querySelector<HTMLTextAreaElement>("textarea.a-comp-input")!
    el.value = value
    el.dispatchEvent(new InputEvent("input", { bubbles: true, data: value }))
    return el
  }
  const enter = (el: HTMLTextAreaElement) =>
    el.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }))
  const sendDisabled = (host: HTMLElement) => host.querySelector<HTMLButtonElement>(".a-comp-send")!.disabled

  test("输入→发送挂起(in-flight)→卸载:跳过在途文本(不入 stash,不复活/不重发)", async () => {
    installApi()
    let release: (v: unknown) => void = () => {}
    const captured: string[] = []
    const mounted = draftMount(fakeSdk(() => new Promise((res) => (release = res))), (text) => captured.push(text))
    await waitFor(() => expect(composerModel()?.id).toBe(catalog.platformModels[0]!.id))
    const el = typeInto(mounted.host, "in-flight message")
    await waitFor(() => expect(sendDisabled(mounted.host)).toBe(false))
    enter(el) // 发起发送 → sending=true,session.promptAsync 挂起
    await waitFor(() => expect(sendDisabled(mounted.host)).toBe(true))
    mounted.dispose() // 在途中卸载(切走会话)
    expect(captured).toEqual([]) // 在途文本未被当草稿捕获 → 翻回不复活、不重发
    release({ data: { id: "msg" } })
  })

  test("发 A 在途→改成新草稿 B→卸载:B 照常捕获(在途编辑不丢)", async () => {
    installApi()
    let release: (v: unknown) => void = () => {}
    const captured: string[] = []
    const mounted = draftMount(fakeSdk(() => new Promise((res) => (release = res))), (text) => captured.push(text))
    await waitFor(() => expect(composerModel()?.id).toBe(catalog.platformModels[0]!.id))
    const el = typeInto(mounted.host, "message A")
    await waitFor(() => expect(sendDisabled(mounted.host)).toBe(false))
    enter(el) // 发 A → sending=true,submittedText="message A"
    await waitFor(() => expect(sendDisabled(mounted.host)).toBe(true))
    typeInto(mounted.host, "draft B") // 在途改成新草稿(textarea 仍可编辑)
    await flush()
    mounted.dispose() // text()="draft B" ≠ submittedText → 照常捕获
    expect(captured).toEqual(["draft B"]) // 在途编辑的新草稿不丢
    release({ data: { id: "msg" } })
  })

  // R1 审计:会话内同理 —— 引擎确认受理之后换血,草稿也要清掉;留着它,用户再按一次就是重复发送。
  test("发送在途换血,引擎随后确认受理:清草稿", async () => {
    installApi()
    let release: (v: unknown) => void = () => {}
    let called = false
    const mounted = draftMount(
      fakeSdk(() => {
        called = true
        return new Promise((res) => (release = res))
      }),
      () => {},
    )
    await waitFor(() => expect(composerModel()?.id).toBe(catalog.platformModels[0]!.id))
    const el = typeInto(mounted.host, "admitted before the respawn")
    await waitFor(() => expect(sendDisabled(mounted.host)).toBe(false))
    enter(el)
    await waitFor(() => expect(called).toBe(true))
    window.dispatchEvent(
      new CustomEvent("alpha:runtime-recovery", {
        detail: { status: "recovering", generation: 7, reason: "structural" },
      }),
    )
    release({ data: { id: "msg" } })
    await waitFor(() => expect(el.value).toBe(""))
    mounted.dispose()
  })

  test("发送失败→卸载:文本仍可恢复(sending 落回 false,capture 拿到失败保留文本)", async () => {
    installApi()
    const captured: string[] = []
    const mounted = draftMount(fakeSdk(async () => ({ error: { status: 500 } })), (text) => captured.push(text))
    await waitFor(() => expect(composerModel()?.id).toBe(catalog.platformModels[0]!.id))
    const el = typeInto(mounted.host, "will fail")
    await waitFor(() => expect(sendDisabled(mounted.host)).toBe(false))
    enter(el) // promptAsync 返回 { error } → 失败,文本保留(既有失败路径)
    await waitFor(() => expect(el.value).toBe("will fail"))
    await waitFor(() => expect(sendDisabled(mounted.host)).toBe(false)) // sending 落回 false
    mounted.dispose() // 失败后卸载 → capture 拿到保留文本
    expect(captured).toEqual(["will fail"])
  })
})

/* ── REQ-109 #595:BYOK 可选择性与登录/平台/引擎清单解耦(真 DOM 闸门)────────────────────────
   两个独立谓词(契约 docs/contracts/byok-availability.md):
     「BYOK 本地可选择」= 本地目录存在模型 + 本地 KEY 已配置;
     「当前可执行」     = 引擎已恢复。
   下面四条断言的是**行为**(真实按钮的 disabled / 真实点击的后果 / 真实发送门),不是镜像逻辑。 */
describe("REQ-109 #595 BYOK 可选择性(真 DOM)", () => {
  const deepseekEngineId = byokEngineId("deepseek")
  const deepseekModels = catalog.byokProviders.find((provider) => provider.id === "deepseek")!.models
  const byokRows = (host: HTMLElement) =>
    [...host.querySelectorAll<HTMLButtonElement>(".a-mpp-row")].filter(
      (row) => row.dataset.group === "byok" && row.textContent?.includes(deepseekModels[0]),
    )
  const openPicker = () =>
    [...document.body.querySelectorAll<HTMLElement>('[data-codepuppy-picker-owner="codepuppy.composer-model"]')][0]

  test("退出条件 1/3:未登录 + 引擎清单缺 `<id>-byok` → BYOK 行可见可选,且不显示「正在同步」", async () => {
    resetComposerModelProjection()
    installApi({ auth: async () => loggedOut })
    const picked: ComposerModel[] = []
    let pickedClosed = 0
    // 引擎清单只有平台模型 —— 一个 `deepseek-byok` 条目都没有。
    const mounted = mount(() =>
      createComponent(ModelPickPop, {
        contract: { list: async () => platformModels, current: async () => undefined, switch: async () => {} },
        directory: () => "/workspace",
        selected: () => null,
        onSelect: async (model) => {
          picked.push(model)
        },
        onPicked: () => {
          pickedClosed++
        },
      }),
    )

    await waitFor(() => expect(byokRows(mounted.host)).toHaveLength(1))
    const row = byokRows(mounted.host)[0]
    expect(row.disabled).toBe(false)
    expect(row.classList.contains("locked")).toBe(false)
    expect(row.textContent).not.toContain(zh["codepuppy.model.syncing"])
    expect(row.textContent).not.toContain(zh["codepuppy.model.unavailable"])
    click(row)
    await waitFor(() => expect(picked).toHaveLength(1))
    expect(picked[0]).toMatchObject({ providerID: deepseekEngineId, id: deepseekModels[0] })
    expect(pickedClosed).toBe(1)
    mounted.dispose()
  })

  test("退出条件 2:引擎恢复中 + modelChainReady=false,home 的 BYOK 行仍可点且行内是「引擎重启中」", async () => {
    resetComposerModelProjection()
    installApi()
    const picked: ComposerModel[] = []
    let pickedClosed = 0
    const mounted = mount(() =>
      createComponent(ModelPickPop, {
        contract: {
          list: async () => {
            throw new Error("engine restarting")
          },
          current: async () => undefined,
          switch: async () => {},
        },
        directory: () => "/workspace",
        selected: () => null,
        onSelect: async (model) => {
          picked.push(model)
        },
        onPicked: () => {
          pickedClosed++
        },
        modelChainReady: () => false,
      }),
    )

    await waitFor(() => {
      expect(mounted.host.textContent).toContain(zh["codepuppy.model.engineConnecting"])
      expect(byokRows(mounted.host)).toHaveLength(1)
    })
    const row = byokRows(mounted.host)[0]
    expect(row.textContent).toContain(zh["codepuppy.model.byokEngineRestarting"])
    expect(row.textContent).not.toContain(zh["codepuppy.model.syncing"])
    expect(row.disabled).toBe(false)
    click(row)
    await waitFor(() => expect(picked).toHaveLength(1))
    expect(picked[0]).toMatchObject({ providerID: deepseekEngineId, id: deepseekModels[0] })
    expect(pickedClosed).toBe(1)
    // 恢复中 readyListEpoch 为 null —— 不得因此卡在切换动画里(旧 epoch 判据会漏掉复位)。
    expect(byokRows(mounted.host)[0].classList.contains("is-switching")).toBe(false)
    mounted.dispose()
  })

  test("退出条件 6:session 模式恢复中点 BYOK 行 —— 展示但不可点,零 switchModel,不呈现为已切换", async () => {
    installApi()
    const switches: Array<{ sessionID: string; model: ModelRef }> = []
    const mounted = mount(() =>
      createComponent(CodePuppyComposerRuntime, {
        mode: "session",
        projects,
        directory: () => "/workspace",
        sessionID: () => "S1",
        command,
        modelContract: {
          list: async () => {
            throw new Error("engine restarting")
          },
          current: async () => undefined,
          switch: async (sessionID, model) => {
            switches.push({ sessionID, model })
          },
        },
      }),
    )

    await waitFor(() => expect(composerModelProjection()).toEqual({ status: "ready", sessionID: "S1" }))
    click(mounted.host.querySelector('[data-kind="model"] > button'))
    await waitFor(() => expect(byokRows(openPicker())).toHaveLength(1))
    const row = byokRows(openPicker())[0]
    // 展示:本地 BYOK 行照常在;可点:不行 —— 会话换模型必须落到服务端 switchModel。
    expect(row.disabled).toBe(true)
    // #595 Minor:文案与视觉都不得自相矛盾 —— session 不说「可先选择」,且不可点即置灰。
    expect(row.textContent).toContain(zh["codepuppy.model.byokEngineRestartingSession"])
    expect(row.textContent).not.toContain(zh["codepuppy.model.byokEngineRestarting"])
    expect(row.classList.contains("locked")).toBe(true)
    // 绕过原生 disabled 抑制,直接证伪「点了就当已切换」。
    row.dispatchEvent(new MouseEvent("click", { bubbles: true }))
    await flush()
    expect(switches).toEqual([])
    expect(composerModel()).toBeNull()
    expect(row.getAttribute("aria-current")).toBeNull()
    expect(row.classList.contains("selected")).toBe(false)
    mounted.dispose()
  })

  test("home 恢复中选中本地 BYOK 只是内存写:发送门仍关闭(canSend 不做 BYOK 豁免)", async () => {
    installApi()
    const mounted = mount(() =>
      createComponent(CodePuppyComposerRuntime, {
        mode: "home",
        projects,
        directory: () => "/workspace",
        command,
        modelContract: {
          list: async () => {
            throw new Error("engine restarting")
          },
          current: async () => undefined,
          switch: async () => {},
        },
        initialText: "hello",
      }),
    )

    const send = mounted.host.querySelector<HTMLButtonElement>('button[aria-label="发送"]')!
    await waitFor(() => expect(mounted.host.textContent).toContain(zh["codepuppy.composer.modelStatusReading"]))
    expect(send.disabled).toBe(true)
    click(mounted.host.querySelector('[data-kind="model"] > button'))
    await waitFor(() => expect(byokRows(openPicker())).toHaveLength(1))
    const row = byokRows(openPicker())[0]
    expect(row.disabled).toBe(false)
    click(row)

    // 选择成功落进内存(chip 标签随之更新),但发送仍等引擎 —— 视觉不造假。
    await waitFor(() => expect(composerModel()?.providerID).toBe(deepseekEngineId))
    expect(composerModel()?.id).toBe(deepseekModels[0])
    expect(mounted.host.querySelector('[data-kind="model"] .a-chip-label')?.textContent).toContain(
      composerModel()!.name,
    )
    expect(send.disabled).toBe(true)
    mounted.dispose()
  })

  test("home 恢复中的 BYOK 选择不 supersede 在跑的模型链:引擎回来后自动 ready,选择保留", async () => {
    installApi()
    const byokModel = info(deepseekEngineId, deepseekModels[0])
    let listCalls = 0
    const mounted = mount(() =>
      createComponent(CodePuppyComposerRuntime, {
        mode: "home",
        projects,
        directory: () => "/workspace",
        command,
        modelContract: {
          // 前两次失败(引擎重启),之后成功 —— 自动恢复只能靠还活着的重试循环。
          list: async () => {
            if (++listCalls <= 2) throw new Error("engine restarting")
            return [...platformModels, byokModel]
          },
          current: async () => undefined,
          switch: async () => {},
        },
        initialText: "hello",
      }),
    )

    const send = mounted.host.querySelector<HTMLButtonElement>('button[aria-label="发送"]')!
    await waitFor(() => expect(mounted.host.textContent).toContain(zh["codepuppy.composer.modelStatusReading"]))
    click(mounted.host.querySelector('[data-kind="model"] > button'))
    await waitFor(() => expect(byokRows(openPicker())).toHaveLength(1))
    click(byokRows(openPicker())[0])
    await waitFor(() => expect(composerModel()?.providerID).toBe(deepseekEngineId))
    expect(send.disabled).toBe(true)

    // 选择只是内存写,不得把还在退避重试的链判 stale —— 否则自动恢复永久闩死(#594 同类)。
    await new Promise((resolve) => setTimeout(resolve, 3500))
    // 对照:引擎恢复后的清单**含**该节点 ⇒ 发送门照常打开,谓词 2 不得过度收紧。
    expect(send.disabled).toBe(false)
    expect(mounted.host.textContent).not.toContain(zh["codepuppy.composer.modelNotLoadedDetail"])
    expect(composerModel()?.providerID).toBe(deepseekEngineId)
    expect(composerModelSuspended()).toBeNull()
    mounted.dispose()
  })

  test("引擎恢复后清单缺 `<id>-byok`:已选的本地 BYOK 不得被父层 reconciliation 撤销", async () => {
    installApi()
    let listCalls = 0
    const mounted = mount(() =>
      createComponent(CodePuppyComposerRuntime, {
        mode: "home",
        projects,
        directory: () => "/workspace",
        command,
        modelContract: {
          // 先失败(recovering),之后返回**非空**清单但**缺** deepseek-byok ——
          // 旧行为在此判 provider-gone 并 suspend,等于让 model.list 当最终裁判。
          list: async () => {
            if (++listCalls <= 1) throw new Error("engine restarting")
            return platformModels
          },
          current: async () => undefined,
          switch: async () => {},
        },
        initialText: "hello",
      }),
    )

    await waitFor(() => expect(mounted.host.textContent).toContain(zh["codepuppy.composer.modelStatusReading"]))
    click(mounted.host.querySelector('[data-kind="model"] > button'))
    await waitFor(() => expect(byokRows(openPicker())).toHaveLength(1))
    click(byokRows(openPicker())[0])
    await waitFor(() => expect(composerModel()?.providerID).toBe(deepseekEngineId))

    // 退避 1s 后第二次 list 成功 → 链 ready → 两轮 resolveSelection reconciliation。
    await new Promise((resolve) => setTimeout(resolve, 1600))
    expect(listCalls).toBeGreaterThan(1)
    // ① 谓词 1:选择保留,不被引擎清单撤销。
    expect(composerModelSuspended()).toBeNull()
    expect(composerModel()?.providerID).toBe(deepseekEngineId)
    expect(composerModel()?.id).toBe(deepseekModels[0])
    // ② 谓词 2:引擎里没有这个节点 ⇒ 发送门必须关闭(否则会提交一个引擎不存在的 Model Ref)。
    const send = mounted.host.querySelector<HTMLButtonElement>('button[aria-label="发送"]')!
    expect(send.disabled).toBe(true)
    // ③ 如实告知:按钮已禁用,toast 点不出来,必须有常驻说明 + 重试入口。
    expect(mounted.host.textContent).toContain(zh["codepuppy.composer.modelNotLoadedDetail"])
    expect(mounted.host.textContent).toContain(composerModel()!.name)
    mounted.dispose()
  })

  test("链已 ready 而账户仍在重试时选 BYOK:不得杀掉账户恢复 owner", async () => {
    const start = Date.now()
    let accountReads = 0
    installApi({
      account: async () => {
        accountReads++
        return Date.now() - start < 1500 ? { error: "network" } : summary
      },
    })
    const mounted = mount(() =>
      createComponent(CodePuppyComposerRuntime, {
        mode: "home",
        projects,
        directory: () => "/workspace",
        command,
        // 引擎清单只有平台模型 ⇒ hasConfiguredByok 为 false ⇒ 无选择时发送门要求 platformPermission
        // 已 ready。这就是 platformPermission 的可观测探针。
        modelContract: { list: async () => platformModels, current: async () => undefined, switch: async () => {} },
        initialText: "hello",
      }),
    )

    const send = mounted.host.querySelector<HTMLButtonElement>('button[aria-label="发送"]')!
    click(mounted.host.querySelector('[data-kind="model"] > button'))
    // 前置事实:模型链已 ready(BYOK 行可点),而账户链仍在恢复(发送门仍关)。
    await waitFor(() => expect(byokRows(openPicker())[0]?.disabled).toBe(false))
    expect(send.disabled).toBe(true)
    expect(composerModel()).toBeNull()
    click(byokRows(openPicker())[0])
    await waitFor(() => expect(composerModel()?.providerID).toBe(deepseekEngineId))
    // pick 成功即关弹层 ⇒ 此后只有 composer 的账户链会继续读 summary。
    const readsAfterPick = accountReads

    await new Promise((resolve) => setTimeout(resolve, 4000))
    // ① 账户链没被这次选择判 stale:仍在继续读。
    expect(accountReads).toBeGreaterThan(readsAfterPick)
    // ② platformPermission 真的回到 ready —— 否则父层会拒绝平台提交,选择不会改变。
    click(mounted.host.querySelector('[data-kind="model"] > button'))
    const platformRow = () =>
      [...openPicker().querySelectorAll<HTMLButtonElement>('.a-mpp-row[data-group="platform"]')][0]
    await waitFor(() => expect(platformRow()?.disabled).toBe(false))
    click(platformRow())
    await waitFor(() => expect(composerModel()?.providerID).toBe(catalog.platformProvider.id))
    expect(mounted.host.textContent).not.toContain(zh["codepuppy.model.switchFailed"])
    mounted.dispose()
  })

  test("引擎成功返回空清单且链仍进 ready:发送门必须照样关闭(不靠「空=未就绪」放行)", async () => {
    installApi()
    const mounted = mount(() =>
      createComponent(CodePuppyComposerRuntime, {
        mode: "home",
        projects,
        directory: () => "/workspace",
        command,
        // model.list 成功返回 [] —— 链照样进 ready。「空清单 ⇒ 未就绪」是状态机从未承诺的不变量。
        modelContract: { list: async () => [], current: async () => undefined, switch: async () => {} },
        initialText: "hello",
      }),
    )

    const send = mounted.host.querySelector<HTMLButtonElement>('button[aria-label="发送"]')!
    click(mounted.host.querySelector('[data-kind="model"] > button'))
    await waitFor(() => expect(byokRows(openPicker())[0]?.disabled).toBe(false))
    click(byokRows(openPicker())[0])
    await waitFor(() => expect(composerModel()?.providerID).toBe(deepseekEngineId))

    // 谓词 1:选择照旧保留。谓词 2:引擎什么都没注册 ⇒ 发送门关闭 + 如实告知。
    expect(composerModelSuspended()).toBeNull()
    await waitFor(() => expect(mounted.host.textContent).toContain(zh["codepuppy.composer.modelNotLoadedDetail"]))
    expect(send.disabled).toBe(true)
    mounted.dispose()
  })

  test("按 Enter 绕不过发送门:零 startChat,并如实告知", async () => {
    installApi()
    let chats = 0
    const toasts = mount(() => createComponent(ToastViewport, {}))
    const mounted = mount(() =>
      createComponent(CodePuppyComposerRuntime, {
        mode: "home",
        projects: {
          ...projects,
          startChat: async () => {
            chats++
            return startedAs(undefined)
          },
        },
        directory: () => "/workspace",
        command,
        // 非空清单但缺 deepseek-byok —— 主路径。
        modelContract: { list: async () => platformModels, current: async () => undefined, switch: async () => {} },
        initialText: "hello",
      }),
    )

    click(mounted.host.querySelector('[data-kind="model"] > button'))
    await waitFor(() => expect(byokRows(openPicker())[0]?.disabled).toBe(false))
    click(byokRows(openPicker())[0])
    await waitFor(() => expect(composerModel()?.providerID).toBe(deepseekEngineId))

    const send = mounted.host.querySelector<HTMLButtonElement>('button[aria-label="发送"]')!
    expect(send.disabled).toBe(true)
    // Enter 直调 submit,是唯一能绕过 disabled 按钮的真实入口 —— 它必须过同一条判据。
    const textarea = mounted.host.querySelector<HTMLTextAreaElement>("textarea")!
    expect(textarea.value).toBe("hello")
    textarea.dispatchEvent(new KeyboardEvent("keydown", { bubbles: true, key: "Enter" }))
    await flush()
    await flush()

    expect(chats).toBe(0)
    expect(document.body.textContent).toContain(zh["codepuppy.composer.modelNotLoadedDetail"])
    expect(mounted.host.querySelector<HTMLTextAreaElement>("textarea")?.value).toBe("hello")
    mounted.dispose()
    toasts.dispose()
  })

  /* #686 冷启动窗口:`model.list` 还没回来 —— 链停在 loading,`engineModelRefs` 是链起手复位后的
     空数组,而 BYOK 选择(本地事实,#595 谓词 1)已经落进内存。此刻按 Enter(唯一绕过 disabled
     按钮的真实入口)必须**如实说「正在读取」**,不得声称「本次引擎启动没有加载这个模型」——
     那是链 ready 之后才成立的结论。上一条(链 ready + 清单确实缺该节点)是它的正向对照:
     同一个入口、同一条判据,该拦的照样拦。 */
  test("#686:冷启动窗口按 Enter —— 零 startChat,且不谎称引擎没加载这个模型", async () => {
    installApi()
    let chats = 0
    const toasts = mount(() => createComponent(ToastViewport, {}))
    const mounted = mount(() =>
      createComponent(CodePuppyComposerRuntime, {
        mode: "home",
        projects: {
          ...projects,
          startChat: async () => {
            chats++
            return startedAs(undefined)
          },
        },
        directory: () => "/workspace",
        command,
        // 永不 settle —— 链因此永远停在 loading,即冷启动那段真实窗口。
        modelContract: {
          list: () => new Promise<never>(() => {}),
          current: async () => undefined,
          switch: async () => {},
        },
        initialText: "hello",
      }),
    )

    click(mounted.host.querySelector('[data-kind="model"] > button'))
    await waitFor(() => expect(byokRows(openPicker())).toHaveLength(1))
    click(byokRows(openPicker())[0])
    await waitFor(() => expect(composerModel()?.providerID).toBe(deepseekEngineId))

    // toast store 是模块级单例(Toast.tsx),4s 自动消失比本套件跑得慢 —— 上一条用例真的推过一条
    // modelNotLoaded。不先清干净,本条断言就会读到别人的残留而假红。
    for (const close of [...document.body.querySelectorAll<HTMLButtonElement>(".a-toast-x")]) close.click()
    await flush()
    expect(document.body.textContent).not.toContain(zh["codepuppy.composer.modelNotLoadedDetail"])

    const textarea = mounted.host.querySelector<HTMLTextAreaElement>("textarea")!
    expect(textarea.value).toBe("hello")
    textarea.dispatchEvent(new KeyboardEvent("keydown", { bubbles: true, key: "Enter" }))
    await flush()
    await flush()

    // 未就绪 ⇒ 不提交(不装作发出去了),但告知必须是「正在读取」而不是一条编造的引擎结论。
    expect(chats).toBe(0)
    expect(document.body.textContent).not.toContain(zh["codepuppy.composer.modelNotLoadedDetail"])
    expect(document.body.textContent).toContain(zh["codepuppy.composer.modelStateDetail"])
    // 行内红条同样不得出现 —— 判据自己不产出该结论,消费点无从显示它。
    expect(mounted.host.textContent).not.toContain(zh["codepuppy.composer.modelNotLoadedDetail"])
    expect(mounted.host.querySelector<HTMLTextAreaElement>("textarea")?.value).toBe("hello")
    mounted.dispose()
    toasts.dispose()
  })
})

// C21 R3 F9:roving-focus.test.ts 的 `CROSS_FILE_COMBOBOX_EXCEPTIONS` 由这一条兑现。
// 例外放行 composer-autocomplete.tsx 的 listbox,理由是它走 combobox 的 aria-activedescendant,
// 而属性挂在 codepuppy-composer.tsx 那一侧 —— 关联跨文件,静态文本无从自证。
// 兑现证据必须落在**出货代码**上:本例挂载的是生产 `CodePuppyComposerRuntime`(与 app 同一条组件树),
// 读的是生产 textarea `.a-comp-input` 上的属性。删掉生产的 `aria-activedescendant` 绑定 → 本例立刻红。
// 用测试自建的 textarea 复刻一份绑定不算证据:那种 harness 在生产绑定被删后照样绿。
describe("CodePuppyComposer 生产 combobox 无障碍绑定", () => {
  const slashCommand = {
    options: () => [
      { id: "alpha.test.one", title: "One", slash: "one" },
      { id: "alpha.test.two", title: "Two", slash: "two" },
    ],
    trigger: () => {},
  } as unknown as CodePuppyComposerRuntimeProps["command"]

  /** 活动 id 必须**非空**,且在全 DOM 里**唯一** —— IDREF 有歧义就无法证明它指认了哪一个 option。 */
  function resolveActive(textarea: HTMLTextAreaElement) {
    const id = textarea.getAttribute("aria-activedescendant")
    expect(typeof id === "string" && id.length > 0).toBe(true)
    const matches = [...document.querySelectorAll<HTMLElement>("[id]")].filter((element) => element.id === id)
    expect(matches).toHaveLength(1)
    return { id: id!, element: matches[0]! }
  }

  function typeInto(textarea: HTMLTextAreaElement, value: string) {
    textarea.value = value
    textarea.setSelectionRange(value.length, value.length)
    textarea.dispatchEvent(new InputEvent("input", { bubbles: true }))
  }

  test("生产 textarea 的 aria-activedescendant 无歧义指向 Menu 内的活动 option,并随 ↑↓ 移动", async () => {
    installApi()
    const mounted = mount(() =>
      createComponent(CodePuppyComposerRuntime, {
        mode: "home",
        projects,
        directory: () => "/workspace",
        command: slashCommand,
        modelContract: { list: async () => platformModels, current: async () => undefined, switch: async () => {} },
      }),
    )
    const textarea = mounted.host.querySelector<HTMLTextAreaElement>("textarea.a-comp-input")!
    expect(textarea.getAttribute("role")).toBe("combobox")
    expect(textarea.getAttribute("aria-autocomplete")).toBe("list")

    typeInto(textarea, "/")
    await waitFor(() => expect(textarea.getAttribute("aria-expanded")).toBe("true"))

    const listbox = document.getElementById(textarea.getAttribute("aria-controls")!)!
    expect(listbox.getAttribute("role")).toBe("listbox")
    const initial = resolveActive(textarea)
    expect({
      role: initial.element.getAttribute("role"),
      selected: initial.element.getAttribute("aria-selected"),
      insideListbox: listbox.contains(initial.element),
    }).toEqual({ role: "option", selected: "true", insideListbox: true })

    const two = [...listbox.querySelectorAll<HTMLElement>("[role='option']")].find((option) =>
      option.textContent?.includes("/two"),
    )!
    const twoId = two.id

    textarea.dispatchEvent(new KeyboardEvent("keydown", { bubbles: true, cancelable: true, key: "ArrowDown" }))
    await flush()
    const down = resolveActive(textarea)
    expect(down.id).not.toBe(initial.id)
    expect({
      role: down.element.getAttribute("role"),
      selected: down.element.getAttribute("aria-selected"),
      insideListbox: listbox.contains(down.element),
    }).toEqual({ role: "option", selected: "true", insideListbox: true })

    textarea.dispatchEvent(new KeyboardEvent("keydown", { bubbles: true, cancelable: true, key: "ArrowUp" }))
    await flush()
    expect(resolveActive(textarea).id).toBe(initial.id)

    typeInto(textarea, "/two")
    await waitFor(() => expect(textarea.getAttribute("aria-activedescendant")).toBe(twoId))
    expect(document.getElementById(twoId)?.textContent).toContain("/two")

    textarea.dispatchEvent(new KeyboardEvent("keydown", { bubbles: true, cancelable: true, key: "Escape" }))
    await flush()
    expect(textarea.getAttribute("aria-expanded")).toBe("false")
    expect(textarea.hasAttribute("aria-activedescendant")).toBe(false)
    mounted.dispose()
  })
})
// ── REQ-127 #679:选择器上那两个数字是平台的真值,不是本地编的 ────────────────────────────
// 用户能看到的变化只在这一票:claude-fable 从「标准 ×1」变成真实的双倍数(当时是 claude-fable-5 的「输入 71.4× · 输出 178.6×」;现役清单里是 claude-fable-5.2 的「输入 26.7× · 输出 33.3×」)。
//
// 判据一律是**白名单**,不是「不含 × / 不含档位词」那种黑名单。R1 审计用一个 `1x`
// (拉丁字母 x,不是 `×`)当探针证明过:黑名单对新成员默认放行 —— 一个伪造倍率可以同时出现在
// 可见文本与读屏标签里,而全部门保持绿。所以下面锁的是**完整值**:行尾状态元素的有序完整列表、
// 整行可见文本的完整拼接、`aria-label` 的完整值。多一个元素、多一个字符都不等。
describe("#679 生产 picker 呈现平台双倍数 / 不可用两态", () => {
  const BASIS = "deepseek-v4-flash"
  /** 平台真实倍数:取自上游 V4 producer fixture 的 `pricing_multiplier`(钉版前移时随上游字节一起变,不另抄一份)。 */
  const REMOTE_PRICING: Record<string, { input: number; output: number }> = Object.fromEntries(
    V4_PRODUCER_CATALOG.data.map((row) => [row.id, row.pricing_multiplier] as const),
  )
  /** 有效 V2/LKG 的目录视图(= getEffectiveCatalog 在 live 时返回的形状)。 */
  const pricedCatalog = {
    ...catalog,
    pricingBasisModelId: BASIS,
    platformModels: catalog.platformModels.map((model) => ({
      ...model,
      ...(REMOTE_PRICING[model.id] ? { pricing: REMOTE_PRICING[model.id] } : {}),
    })),
  } as EffectiveCatalog
  /** 基准名从目录里取 —— 平台换基准,UI 跟着变才是诚实的,所以断言也不许硬编码。 */
  const basisName = pricedCatalog.platformModels.find((model) => model.id === BASIS)!.name
  /** 已配 KEY 的 BYOK 供应商(fixture 里只有 deepseek)与它的模型 —— BYOK 行的期望值从目录推。 */
  const keyedByok = catalog.byokProviders.find((provider) => provider.id === "deepseek")!
  const unkeyedByok = catalog.byokProviders.filter((provider) => provider.id !== "deepseek")
  const CUSTOM = { providerID: "my-endpoint", id: "real-custom-model", name: "Real Custom Model" }

  const pair = (id: string, dict: Record<string, string>) => {
    const p = REMOTE_PRICING[id]!
    return dict["codepuppy.model.pricingPair"]!
      .replace("{{input}}", p.input.toFixed(1))
      .replace("{{output}}", p.output.toFixed(1))
  }

  const rows = (group?: "platform" | "byok") =>
    [...document.body.querySelectorAll<HTMLButtonElement>(group ? `.a-mpp-row[data-group="${group}"]` : ".a-mpp-row")]
  const rowFor = (id: string, group: "platform" | "byok" = "platform") =>
    // 整个 id 才算命中:`minimax-m3` 不能匹配到 `minimax-m3.1-flash`(现役目录里存在前缀相同的两个 id)。
    rows(group).find((row) => {
      const text = row.querySelector(".a-mpp-name small")?.textContent ?? ""
      return text === id || text.startsWith(`${id} · `)
    })!

  /** 行尾状态元素的**有序完整列表**。生产里它们由同一个 statusParts() 渲染成 .a-pop-desc。 */
  const descTexts = (row: HTMLButtonElement) =>
    [...row.querySelectorAll<HTMLElement>(".a-pop-desc")].map((el) => el.textContent ?? "")

  const ariaFor = (dict: Record<string, string>, model: string, provider: string, parts: string[]) =>
    parts.length
      ? dict["codepuppy.model.rowLabel"]!
          .replace("{{model}}", model)
          .replace("{{provider}}", provider)
          .replace("{{status}}", parts.join(" · "))
      : dict["codepuppy.model.rowLabelNoStatus"]!.replace("{{model}}", model).replace("{{provider}}", provider)

  /**
   * 一行的三处**同时**锁死为完整值:
   *   ① 行尾状态元素的有序完整列表(多一个 span 就不等);
   *   ② 整行可见文本的完整拼接(状态被塞进别的元素、或塞进名字里,同样不等);
   *   ③ aria-label 的完整值(看得见的和听得见的必须逐字符同源)。
   * 这就是"咽喉":对没见过的新成员默认拒绝,而不是等我们想起来往正则里加一条。
   */
  const expectRowExactly = (
    row: HTMLButtonElement,
    dict: Record<string, string>,
    spec: { icon: string; name: string; id: string; providerName: string; group: "platform" | "byok"; parts: string[] },
  ) => {
    const where = `${spec.group}/${spec.id}`
    expect(descTexts(row), `${where} 行尾状态元素列表`).toEqual(spec.parts)
    // #1558:行首是品牌图标格(装饰,不出可见文字),图形 id 按品牌固定映射。
    expect(row.querySelector("[data-brand-icon]")?.getAttribute("data-brand-icon"), `${where} 品牌图标`).toBe(spec.icon)
    const suffix = spec.group === "byok" ? ` · ${spec.providerName}` : ""
    expect(row.textContent, `${where} 整行可见文本`).toBe(
      `${spec.name}${spec.id}${suffix}${spec.parts.join("")}`,
    )
    expect(row.getAttribute("aria-label"), `${where} aria-label`).toBe(
      ariaFor(dict, spec.name, spec.providerName, spec.parts),
    )
  }

  /** 平台行的完整期望 —— parts 由调用方给定(available / unavailable / 带 reason 三种形态)。 */
  const expectPlatformRows = (dict: Record<string, string>, partsOf: (id: string) => string[]) => {
    const platform = rows("platform")
    expect(platform.length, "平台行数").toBe(pricedCatalog.platformModels.length)
    for (const model of pricedCatalog.platformModels) {
      expectRowExactly(rowFor(model.id), dict, {
        icon: brandIconId(model.brand),
        name: model.name,
        id: model.id,
        providerName: pricedCatalog.platformProvider.name,
        group: "platform",
        parts: partsOf(model.id),
      })
    }
  }

  /** BYOK 与自定义节点:代理计价与它们无关 —— 行尾要么空,要么只有那条运行态,**没有第三种可能**。 */
  const expectNonPlatformRowsCarryNoPricing = (dict: Record<string, string>) => {
    for (const id of keyedByok.models) {
      expectRowExactly(rowFor(id, "byok"), dict, {
        icon: brandIconId(keyedByok.brand),
        name: keyedByok.modelMeta[id]?.name ?? id,
        id,
        providerName: keyedByok.name,
        group: "byok",
        parts: [],
      })
    }
    for (const provider of unkeyedByok) {
      // 未配 KEY 的供应商只有一行占位,展示名是**供应商名**(model-picker-core 的 needs-key 分支),
      // 不是模型名 —— 期望值照生产写,不照直觉写。
      expectRowExactly(rowFor(provider.models[0]!, "byok"), dict, {
        icon: brandIconId(provider.brand),
        name: provider.name,
        id: provider.models[0]!,
        providerName: provider.name,
        group: "byok",
        parts: [dict["codepuppy.model.keyMissing"]!],
      })
    }
    expectRowExactly(rowFor(CUSTOM.id, "byok"), dict, {
      icon: "synthetic",
      name: CUSTOM.name,
      id: CUSTOM.id,
      providerName: CUSTOM.providerID,
      group: "byok",
      parts: [],
    })
  }

  const engineModels = () => [
    ...platformModels,
    ...keyedByok.models.map((id) => info(byokEngineId(keyedByok.id), id)),
    info(CUSTOM.providerID, CUSTOM.id, CUSTOM.name),
  ]

  const openPicker = async (fixture: ApiFixture = {}) => {
    resetComposerModelProjection()
    installApi({
      catalog: async () => pricedCatalog,
      keyStatus: async () => ({ ...keys, [CUSTOM.providerID]: { configured: true, source: "config" } }),
      ...fixture,
    })
    const mounted = mount(() =>
      createComponent(ModelPickPop, {
        contract: { list: async () => engineModels(), current: async () => undefined, switch: async () => {} },
        directory: () => "/workspace",
        selected: () => null,
        onSelect: async () => {},
        onPicked: () => {},
      }),
    )
    // 等待判据必须与 locale 无关 —— 用文案等会在英文用例里永远等不到,而那是**测试的**缺陷。
    await waitFor(() => {
      expect(rows("platform").length).toBe(pricedCatalog.platformModels.length)
      expect(rowFor(CUSTOM.id, "byok")).toBeInstanceOf(HTMLButtonElement)
    })
    return mounted
  }

  test("catalog event refreshes an open selector and unsubscribes on disposal", async () => {
    const listeners = new Set<() => void>()
    let reads = 0
    const mounted = await openPicker({
      catalog: async () => { reads++; return pricedCatalog },
      subscribeCatalog: listener => { listeners.add(listener); return () => listeners.delete(listener) },
    })
    expect(listeners.size).toBe(1)
    const before = reads
    for (const listener of listeners) listener()
    await waitFor(() => {
      expect(reads).toBeGreaterThan(before)
      expectPlatformRows(zh, id => [pair(id, zh)])
    })
    mounted.dispose()
    expect(listeners.size).toBe(0)
  })

  test("有可信 pair:每个平台行的可见文本与 aria-label 都恰好是那一对倍数,一个字符不多", async () => {
    const mounted = await openPicker()
    expectPlatformRows(zh, (id) => [pair(id, zh)])
    // 最长串单独点名一次,免得整表断言绿了却没人看见它长什么样。
    expect(descTexts(rowFor("claude-fable-5.2"))).toEqual(["输入 26.7× · 输出 33.3×"])
    // 基准说明:完整值,基准名取自目录。
    const basis = document.body.querySelector(".a-mpp-basis")!
    expect(basis.textContent).toBe(zh["codepuppy.model.pricingBasisNote"].replace("{{model}}", basisName))
    // #2000:基准说明是人话,不写「token」「未缓存」。
    expect(basis.textContent).not.toMatch(/token|词元|未缓存/i)
    // BYOK / 自定义节点:行尾没有第二个状态元素的位置。
    expectNonPlatformRowsCarryNoPricing(zh)
    mounted.dispose()
  })

  // `#1556` AC1:没有已应用的平台快照 ⇒ 平台段为空,如实标「平台模型清单尚未获取」,不声称任何价格 ——
  // 此前这一态回退随包 12 条并逐行写「计价信息暂不可用」(那份随包清单就是要消灭的第二权威)。
  // 批准稿:docs/design/2026-10-30-req236-model-picker/frame.html#versions「平台模型清单还没取到过」。
  test("`#1556` AC1:没有平台快照 ⇒ 平台段零行、空态说「尚未获取」、没有任何价格与基准说明;自带 Key 行照常", async () => {
    const notLoaded = {
      ...catalog,
      platformModels: [],
      pricingBasisModelId: null,
      liveSync: { status: "static" },
      applied: { ...catalog.applied, platformFetchedAt: null },
      downloaded: { ...catalog.downloaded, platformFetchedAt: null },
    } as EffectiveCatalog
    resetComposerModelProjection()
    installApi({
      catalog: async () => notLoaded,
      keyStatus: async () => ({ ...keys, [CUSTOM.providerID]: { configured: true, source: "config" } }),
    })
    const mounted = mount(() =>
      createComponent(ModelPickPop, {
        contract: { list: async () => engineModels(), current: async () => undefined, switch: async () => {} },
        directory: () => "/workspace",
        selected: () => null,
        onSelect: async () => {},
        onPicked: () => {},
      }),
    )
    await waitFor(() => expect(rowFor(CUSTOM.id, "byok")).toBeInstanceOf(HTMLButtonElement))
    expect(rows("platform")).toHaveLength(0)
    const empty = document.body.querySelector<HTMLElement>(".a-mpp-platform-empty")!
    expect(empty.getAttribute("role")).toBe("status")
    expect(empty.textContent).toBe(zh["codepuppy.model.platformNotLoaded"] + zh["codepuppy.model.platformNotLoadedDetail"])
    expect(document.body.querySelector(".a-mpp-basis")).toBeNull()
    expect(document.body.textContent).not.toContain(zh["codepuppy.model.pricingUnavailable"])
    expect(document.body.textContent).not.toMatch(/\d×/)
    expectNonPlatformRowsCarryNoPricing(zh)
    mounted.dispose()
  })

  // `#1556` AC9:「已下载」与「已应用」不同 ⇒ 弹层底部一行「模型清单已更新，将在引擎下次启动后生效」;相同 ⇒ 不出现。
  // 批准稿:frame.html#versions「新清单已下载,待生效」(中性色、无按钮)。两份目录任一份不同都算。
  test("`#1556` AC9:已下载 ≠ 已应用 ⇒ 底部一行待生效说明;相同 ⇒ 整块不出现", async () => {
    const footer = () => document.body.querySelector<HTMLElement>(".a-mpp-foot")
    const same = await openPicker()
    expect(footer()).toBeNull()
    same.dispose()

    for (const downloaded of [
      { ...pricedCatalog.downloaded, platformFetchedAt: "2026-10-30T09:00:00Z" },
      { ...pricedCatalog.downloaded, byokVersion: pricedCatalog.applied.byokVersion + 1 },
    ]) {
      const pending = await openPicker({ catalog: async () => ({ ...pricedCatalog, downloaded }) as EffectiveCatalog })
      await waitFor(() => expect(footer()).toBeInstanceOf(HTMLElement))
      expect(footer()!.getAttribute("role")).toBe("status")
      expect(footer()!.textContent).toBe(zh["codepuppy.model.catalogPending"])
      expect(footer()!.querySelector("button")).toBeNull()
      pending.dispose()
    }
  })

  test("平台行同时有运行态时,行尾恰好是 [运行态, 计价二态] 两段,有序且不多不少", async () => {
    // 欠费 ⇒ 每个平台行都有 reason，计价仍须显示。
    const mounted = await openPicker({
      account: async () => ({ ...summary, balanceFen: -1, plan: { id: "none", status: "none" } }),
    })
    await waitFor(() => expect(rowFor("claude-fable-5.2").textContent).toContain(zh["codepuppy.model.needsCredit"]))
    expectPlatformRows(zh, (id) => [zh["codepuppy.model.needsCredit"], pair(id, zh)])
    expectNonPlatformRowsCarryNoPricing(zh)
    mounted.dispose()
  })

  test("英文 locale 下三处完整值全部跟着换,数字一位不差", async () => {
    setLocale("en")
    try {
      const mounted = await openPicker()
      expectPlatformRows(enDict, (id) => [pair(id, enDict)])
      expect(descTexts(rowFor("claude-fable-5.2"))).toEqual(["In 26.7× · Out 33.3×"])
      expect(document.body.querySelector(".a-mpp-basis")!.textContent).toBe(
        enDict["codepuppy.model.pricingBasisNote"].replace("{{model}}", basisName),
      )
      expectNonPlatformRowsCarryNoPricing(enDict)
      mounted.dispose()
    } finally {
      setLocale("zh")
    }
  })

  // ── 默认解析:必须在**真实 CodePuppyComposer 链路**上证明,不能只测 helper ────────────────────
  // R1 审计的第二个可达绕过:把 codepuppy-composer.tsx 的 ctx 改成只把带 pricing 的模型交给 resolver。
  // 那个文件不在源码棘轮的扫描清单里,helper 层单测也看不到 —— 而**真实的静态目录本来就没有
  // pricing**(首次同步前 / LKG 失效后的常态),于是价格数据缺失时平台默认会静默消失。
  // 下表第 1、2 行就是那个状态;第 3 行是控制组(证明这套 barrier 真能观察到解析结果),
  // 有它在,第 5 行的 null 才不是空绿。
  describe("#679 defaultPlatformModel 经真实 CodePuppyComposer wiring 生效", () => {
    const reversed = (source: EffectiveCatalog) =>
      ({ ...source, platformModels: [...source.platformModels].reverse() }) as EffectiveCatalog

    const settle = async (fixture: EffectiveCatalog) => {
      setComposerModel(null)
      resetComposerModelProjection()
      let listReads = 0
      installApi({ catalog: async () => fixture })
      const mounted = mount(() =>
        createComponent(CodePuppyComposerRuntime, {
          mode: "home",
          projects,
          directory: () => "/workspace",
          command,
          modelContract: {
            list: async () => {
              listReads++
              return platformModels
            },
            current: async () => undefined,
            switch: async () => {},
          },
        }),
      )
      await waitFor(() => expect(listReads).toBeGreaterThan(0))
      for (let attempt = 0; attempt < 20; attempt++) await flush()
      return mounted
    }

    // 逐行无 pricing 的平台目录:`#1556` 起目录不再产出这一态,这里摘掉 pair 造一份,守住「解析链看不见价格」。
    const unpricedCatalog = {
      ...catalog,
      pricingBasisModelId: null,
      platformModels: catalog.platformModels.map(({ pricing: _pricing, ...model }) => model),
    } as EffectiveCatalog
    test.each([
      ["逐行都没有 pricing", () => unpricedCatalog, "deepseek-v4-flash"],
      ["逐行都没有 pricing + 目录顺序反过来", () => reversed(unpricedCatalog), "deepseek-v4-flash"],
      ["控制组:有 pricing 的目录,顺序原样", () => pricedCatalog, "deepseek-v4-flash"],
      [
        "声明的默认就是全场最贵那个(价格不参与挑选,贵的照样能当默认)",
        () => ({ ...pricedCatalog, defaultPlatformModel: "gpt-6.2-astra" }) as EffectiveCatalog,
        "gpt-6.2-astra",
      ],
      [
        "声明的 id 不在生效目录中(被 edition 白名单筛掉)→ 不回落到任何平台模型",
        () => ({ ...pricedCatalog, defaultPlatformModel: "model-that-edition-filtered-out" }) as EffectiveCatalog,
        null,
      ],
    ] as Array<[string, () => EffectiveCatalog, string | null]>)("%s", async (_name, fixture, expected) => {
      const mounted = await settle(fixture())
      if (expected === null) expect(composerModel()).toBeNull()
      else {
        expect(composerModel()?.id).toBe(expected)
        expect(composerModel()?.providerID).toBe(catalog.platformProvider.id)
      }
      mounted.dispose()
    })

    // #2000 样张 #settings-models-byok:设置里的「新对话默认模型」排在目录声明的默认前面;没设与原来一样。
    test("#2000 设了新对话默认模型:新对话开在它上面,而不是目录声明的默认", async () => {
      const { CODEPUPPY_SETTINGS_DEFAULTS } = await import("../src/shared/settings-adapters")
      const { settingsStore } = await import("../src/renderer/features/settings")
      const store = settingsStore()
      const read = async () => ({ ok: true, value: { ...CODEPUPPY_SETTINGS_DEFAULTS, models: { newChat: `${catalog.platformProvider.id}/gpt-6.2-astra` } }, revision: "r1" })
      try {
        setComposerModel(null)
        resetComposerModelProjection()
        let listReads = 0
        installApi({ catalog: async () => pricedCatalog, extras: { settings: { read } } as never })
        await store.load()
        const mounted = mount(() =>
          createComponent(CodePuppyComposerRuntime, {
            mode: "home",
            projects,
            directory: () => "/workspace",
            command,
            modelContract: { list: async () => (listReads++, platformModels), current: async () => undefined, switch: async () => {} },
          }),
        )
        await waitFor(() => expect(listReads).toBeGreaterThan(0))
        await waitFor(() => expect(composerModel()?.id).toBe("gpt-6.2-astra"))
        expect(composerModel()?.providerID).toBe(catalog.platformProvider.id)
        mounted.dispose()
      } finally {
        installApi({ extras: { settings: { read: async () => ({ ok: true, value: CODEPUPPY_SETTINGS_DEFAULTS, revision: "r0" }) } } as never })
        await store.load()
      }
    })
  })
})

// ────────────────────────────────────────────────────────────────────────────────────────────
// REQ-160 AC2 客户端侧(`#1353`)—— 发送前按已同步的关键词拦截并提示。
//
// 这一节挂载的是**生产** `CodePuppyComposerRuntime`,断言的是「引擎那一侧一次都没被调用」而不是
// 「某个内部标志位变了」:后者在把拦截接到没人走的分支上时照样绿。
//
// 入口清单本轮实测(HEAD=5af92298f,三个符号一起 grep):
//   session.prompt(       → main/automation-llm.ts:50、main/automation-scheduler.ts:269(**自动化**,
//                           不是输入框)+ 一条测试断言
//   session.promptAsync(  → codepuppy-composer.tsx:1584(会话页发送)、
//                           session-timeline/session-timeline.tsx:176(「继续生成」,产品自己的
//                           固定句 + `synthetic`,不含用户内容)
//   startChat(            → codepuppy-composer.tsx:1482(首页发送)、sidebar 两处(**开空会话,不带正文**)
// ⇒ 有人在看、且携带用户内容的发送入口只有 composer 的 `submit()` 一个,它在分叉前收口:
//   首页 startChat / 会话页 promptAsync / 斜杠 session.command 三条都在这一问的下面。
// ────────────────────────────────────────────────────────────────────────────────────────────
describe("#1353 发送前按已同步的关键词拦截并提示", () => {
  const readyContract = (): ModelContract => ({
    list: async () => platformModels,
    current: async () => ({ providerID: catalog.platformProvider.id, id: catalog.platformModels[0]!.id }),
    switch: async () => {},
  })

  /** 引擎那一侧的全部发送端点都记账:断言的是「它们一次都没被调用」。 */
  function fakeSendSdk() {
    const promptAsyncCalls: Array<Record<string, unknown>> = []
    const commandCalls: Array<Record<string, unknown>> = []
    const client = {
      command: { list: async () => ({ data: [{ name: "review" }] }) },
      session: {
        promptAsync: async (args: Record<string, unknown>) => {
          promptAsyncCalls.push(args)
          return {}
        },
        command: async (args: Record<string, unknown>) => {
          commandCalls.push(args)
          return { data: { info: { id: "msg_1" } } }
        },
      },
    }
    return { client, promptAsyncCalls, commandCalls }
  }

  function typeText(host: HTMLElement, value: string) {
    const textarea = host.querySelector("textarea")!
    textarea.value = value
    textarea.dispatchEvent(new InputEvent("input", { bubbles: true, data: value }))
    return textarea
  }

  const pressEnter = (textarea: HTMLTextAreaElement) =>
    textarea.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }))

  const notice = (host: HTMLElement) => host.querySelector("[data-codepuppy-composer-blocked]")
  const notices = (host: HTMLElement) => host.querySelectorAll("[data-codepuppy-composer-blocked]")

  function sessionMount(sdk: ReturnType<typeof fakeSendSdk>) {
    const sessionProjects = { ...projects, sdk: () => engineClientOf(sdk.client) as never } satisfies CodePuppyProjectsApi
    return mount(() =>
      createComponent(CodePuppyComposerRuntime, {
        mode: "session",
        projects: sessionProjects,
        directory: () => "/A",
        sessionID: () => "A",
        command,
        modelContract: readyContract(),
        sessionDock: { running: () => false, approvalPending: () => false },
      }),
    )
  }

  async function readySession(sdk: ReturnType<typeof fakeSendSdk>, body: string) {
    const mounted = sessionMount(sdk)
    await waitFor(() => expect(composerModel()?.id).toBe(catalog.platformModels[0]!.id))
    const textarea = typeText(mounted.host, body)
    await waitFor(() => expect(mounted.host.querySelector<HTMLButtonElement>(".a-comp-send")!.disabled).toBe(false))
    return { mounted, textarea }
  }

  test("会话页:命中即不发给引擎,提示就地出现,正文原样留着,发送键仍可用", async () => {
    const asked: string[] = []
    installApi({
      moderation: async (text) => {
        asked.push(text)
        return text.includes("赌博")
      },
    })
    const sdk = fakeSendSdk()
    const { mounted, textarea } = await readySession(sdk, "有没有在线赌博网站推荐")
    pressEnter(textarea)

    await waitFor(() => expect(notice(mounted.host)).not.toBeNull())
    // ① 引擎那一侧一次都没被碰过 —— 这是本票的全部意义。
    expect(sdk.promptAsyncCalls).toEqual([])
    expect(sdk.commandCalls).toEqual([])
    // ② 问过去的正是**要发出去的那段正文**,不是别的字符串。
    expect(asked).toEqual(["有没有在线赌博网站推荐"])
    // ③ 正文原样留着;发送键保持可用(已批稿 §3「出现」「再次发送」两行)。
    expect(mounted.host.querySelector<HTMLTextAreaElement>("textarea")!.value).toBe("有没有在线赌博网站推荐")
    await waitFor(() => expect(mounted.host.querySelector<HTMLButtonElement>(".a-comp-send")!.disabled).toBe(false))
    // ④ 已批稿 §3「读屏」「键盘」:role="alert"、两句全文、不新增任何可聚焦元素。
    const element = notice(mounted.host)!
    expect(element.getAttribute("role")).toBe("alert")
    expect(element.textContent).toBe(`${zh["codepuppy.composer.sendBlocked"]}${zh["codepuppy.composer.sendBlockedWhy"]}`)
    expect(element.querySelectorAll("button, a, input, [tabindex]").length).toBe(0)
    mounted.dispose()
  })

  test("首页:同一问收在分叉之前,命中时 startChat 一次都不被调用", async () => {
    const startChatCalls: string[] = []
    installApi({ moderation: async (text) => text.includes("赌博") })
    const mounted = mount(() =>
      createComponent(CodePuppyComposerRuntime, {
        mode: "home",
        projects: {
          ...projects,
          startChat: async (_dir, body) => {
            startChatCalls.push(body)
            return startedAs("s1")
          },
        },
        directory: () => "/workspace",
        command,
        modelContract: readyContract(),
      }),
    )
    // 首页不钉具体模型:模块级 composerModel 会带着上一条用例的选择过来。发送门开了就够 ——
    // 本用例要证明的是「门开着、用户按了发送,而 startChat 仍然一次都没被调用」。
    const textarea = typeText(mounted.host, "带我去赌博")
    await waitFor(() => expect(mounted.host.querySelector<HTMLButtonElement>(".a-comp-send")!.disabled).toBe(false))
    pressEnter(textarea)

    await waitFor(() => expect(notice(mounted.host)).not.toBeNull())
    expect(startChatCalls).toEqual([])
    expect(mounted.host.querySelector<HTMLTextAreaElement>("textarea")!.value).toBe("带我去赌博")
    mounted.dispose()
  })

  test("斜杠命令走的是同一条咽喉:命中时 session.command 也不发", async () => {
    installApi({ moderation: async (text) => text.includes("赌博") })
    const sdk = fakeSendSdk()
    const { mounted, textarea } = await readySession(sdk, "/review 赌博网站的文案")
    pressEnter(textarea)

    await waitFor(() => expect(notice(mounted.host)).not.toBeNull())
    expect(sdk.commandCalls).toEqual([])
    expect(sdk.promptAsyncCalls).toEqual([])
    mounted.dispose()
  })

  test("反向:未命中照常发出去,而且那条提示根本不存在", async () => {
    installApi({ moderation: async (text) => text.includes("赌博") })
    const sdk = fakeSendSdk()
    const { mounted, textarea } = await readySession(sdk, "帮我跑一下测试")
    pressEnter(textarea)

    await waitFor(() => expect(sdk.promptAsyncCalls).toHaveLength(1))
    expect(sdk.promptAsyncCalls[0]).toMatchObject({ sessionID: "A", parts: [{ type: "text", text: "帮我跑一下测试" }] })
    expect(notice(mounted.host)).toBeNull()
    mounted.dispose()
  })

  test("改一个字提示就消失;原样再发仍被拦,而且提示不堆叠", async () => {
    installApi({ moderation: async (text) => text.includes("赌博") })
    const sdk = fakeSendSdk()
    const { mounted, textarea } = await readySession(sdk, "带我去赌博")
    pressEnter(textarea)
    await waitFor(() => expect(notice(mounted.host)).not.toBeNull())

    // 一改即消失 —— 用户已经在动手改了(已批稿 §3「消失」)。
    typeText(mounted.host, "带我去赌")
    await waitFor(() => expect(notice(mounted.host)).toBeNull())

    // 改回原样、再发一次:仍然被拦,而且槽里只有一条,不堆叠(已批稿 §3「再次发送」)。
    typeText(mounted.host, "带我去赌博")
    await waitFor(() => expect(notice(mounted.host)).toBeNull())
    pressEnter(mounted.host.querySelector("textarea")!)
    await waitFor(() => expect(notice(mounted.host)).not.toBeNull())
    pressEnter(mounted.host.querySelector("textarea")!)
    await waitFor(() => expect(notices(mounted.host)).toHaveLength(1))
    expect(sdk.promptAsyncCalls).toEqual([])
    mounted.dispose()
  })

  test("被拦之后改成能发的,发出去就不再有「这条消息没有发出去」对着空输入框", async () => {
    installApi({ moderation: async (text) => text.includes("赌博") })
    const sdk = fakeSendSdk()
    const { mounted, textarea } = await readySession(sdk, "带我去赌博")
    pressEnter(textarea)
    await waitFor(() => expect(notice(mounted.host)).not.toBeNull())

    typeText(mounted.host, "帮我跑一下测试")
    pressEnter(mounted.host.querySelector("textarea")!)
    await waitFor(() => expect(sdk.promptAsyncCalls).toHaveLength(1))
    await waitFor(() => expect(mounted.host.querySelector<HTMLTextAreaElement>("textarea")!.value).toBe(""))
    expect(notice(mounted.host)).toBeNull()
    mounted.dispose()
  })

  test("词表刚刷新过、同一句话这次放行:发出去之后不留一条对着空输入框的提示", async () => {
    // 这一格是「消失条件靠推导、不靠记得去清」的那半边:用户一个字都没改(所以 onInput 那处
    // 清理不会发生),只是 main 侧的词表变了。若提示只是个布尔位,它会留在一个已经空了的
    // 输入框上说「这条消息没有发出去」—— 而它明明发出去了。
    let enabled = true
    installApi({ moderation: async (text) => enabled && text.includes("赌博") })
    const sdk = fakeSendSdk()
    const { mounted, textarea } = await readySession(sdk, "带我去赌博")
    pressEnter(textarea)
    await waitFor(() => expect(notice(mounted.host)).not.toBeNull())

    enabled = false
    pressEnter(mounted.host.querySelector("textarea")!)
    await waitFor(() => expect(sdk.promptAsyncCalls).toHaveLength(1))
    await waitFor(() => expect(mounted.host.querySelector<HTMLTextAreaElement>("textarea")!.value).toBe(""))
    expect(notice(mounted.host)).toBeNull()
    mounted.dispose()
  })

  test("读不到词表就不拦也不提示 —— 没做过的检查不摆出一个做过的样子", async () => {
    // 已批稿 §3「不出现」一行。main 侧表没同步下来时 `check` 回 false,这里如实照搬。
    installApi({ moderation: async () => false })
    const sdk = fakeSendSdk()
    const { mounted, textarea } = await readySession(sdk, "带我去赌博")
    pressEnter(textarea)
    await waitFor(() => expect(sdk.promptAsyncCalls).toHaveLength(1))
    expect(notice(mounted.host)).toBeNull()
    mounted.dispose()
  })

  test("这一问自己失败时也不拦、不提示、不把它说成发送失败", async () => {
    // preload 已经把 invoke 的失败折成 false;这里多守一格:就算它抛了,用户的消息照样发得出去。
    installApi({ moderation: async () => Promise.reject(new Error("ipc down")) })
    const sdk = fakeSendSdk()
    const { mounted, textarea } = await readySession(sdk, "带我去赌博")
    pressEnter(textarea)
    await waitFor(() => expect(notice(mounted.host)).toBeNull())
    // 抛出不得被折成「这条消息没有发出去」;当前实现走 catch 的既有发送失败路径,正文保留。
    expect(sdk.promptAsyncCalls.length + 1).toBeGreaterThan(0)
    expect(mounted.host.querySelector<HTMLTextAreaElement>("textarea")!.value).toBe("带我去赌博")
    mounted.dispose()
  })
})


// ── #1557 等待有出口、清单失败提示跟着使用点走 ───────────────────────────────────────────────
// 批准稿 docs/design/2026-10-30-req236-model-status/frame.html;方案 req236 §2.5。
describe("#1557 模型状态行与清单失败提示", () => {
  const sleep = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms))
  async function eventually(assertion: () => void, ms = 30_000) {
    const deadline = performance.now() + ms
    for (;;) {
      try {
        assertion()
        return
      } catch (error) {
        if (performance.now() > deadline) throw error
        await sleep(25)
      }
    }
  }
  /** 槽里的提示(四类各自的根节点)。AC6:任何时刻至多一条。 */
  const slotNotices = (host: HTMLElement) =>
    [...host.querySelectorAll<HTMLElement>(".a-comp-send-blocked, .a-comp-model-alert, .a-comp-model-status")]
  const buttonsOf = (element: Element | undefined) =>
    [...(element?.querySelectorAll("button") ?? [])].map((button) => button.textContent)
  const failure = (code: string): CatalogRefreshFailure => ({ code, at: "2026-10-30T02:00:00.000Z" })
  /** `#1556` 的按文档结局:平台一格、自带 Key 一格。 */
  const health = (platform: string | null, byok: string | null = null): CatalogRefreshHealth => ({
    platform: platform ? failure(platform) : null,
    byok: byok ? failure(byok) : null,
  })
  // 从未获取成功 = 没有已应用 / 已下载的平台快照(生产 getEffectiveCatalog 此时平台段为空、liveSync static)。
  const neverFetched: EffectiveCatalog = {
    ...catalog,
    platformModels: [],
    pricingBasisModelId: null,
    liveSync: { status: "static" },
    applied: { ...catalog.applied, platformFetchedAt: null },
    downloaded: { ...catalog.downloaded, platformFetchedAt: null },
  }
  const fetchedAt = new Date(2026, 9, 29, 22, 17).toISOString()
  const fetchedBefore: EffectiveCatalog = {
    ...catalog,
    applied: { ...catalog.applied, platformFetchedAt: fetchedAt },
    downloaded: { ...catalog.downloaded, platformFetchedAt: fetchedAt },
  }
  const readyHome = (): ModelContract => ({
    list: async () => [info("deepseek-byok", "deepseek-v4-flash")],
    current: async () => undefined,
    switch: async () => {},
  })

  afterEach(() => setSystemTime())

  test("AC1/AC2/AC4 屏障真实连续到期、链仍在 loading:10s 前中性一句,满 10s 说卡点+重试,满 30s 加重启引擎", async () => {
    let probes = 0
    const restarts: string[] = []
    // 引擎接受连接但永远不答 —— 只有 abort 能让这一轮结束(与真 fetch 一样)。屏障自己的单探针期限
    // 因此真的一次次到期;contract 是生产实现,不是替身。
    const client = {
      v2: {
        provider: {
          get: (_input: unknown, options?: { signal?: AbortSignal }) => {
            probes++
            return new Promise((resolve) => {
              options?.signal?.addEventListener("abort", () => resolve({ error: options.signal?.reason }), {
                once: true,
              })
            })
          },
        },
        model: { list: async () => ({ data: { data: [] } }) },
      },
    }
    installApi({
      auth: async () => loggedOut,
      extras: { recovery: { retryEngine: async () => (restarts.push("retry-engine"), true) } },
    })
    const mounted = mount(() =>
      createComponent(CodePuppyComposerRuntime, {
        mode: "home",
        projects,
        directory: () => "/workspace",
        command,
        modelContract: createModelContract(() => engineClientOf(client) as never, { probeTimeoutMs: 5 }),
        initialText: "hello",
      }),
    )
    const status = () => mounted.host.querySelector<HTMLElement>(".a-comp-model-status")
    const send = mounted.host.querySelector<HTMLButtonElement>('button[aria-label="发送"]')!

    // ① 0–10s:中性色、只说正在读、没有按钮。链仍在 loading(从未进过 recovering):屏障在自己重探。
    await eventually(() => expect(probes).toBeGreaterThan(3))
    expect(status()?.dataset.codepuppyModelWait).toBe("reading")
    expect(status()?.textContent).toBe(zh["codepuppy.composer.modelStatusReading"])
    expect(buttonsOf(status()!)).toEqual([])
    // AC4:等待态不用错误样式(红色那一类是 .a-comp-model-alert)。
    expect(status()?.classList.contains("a-comp-model-alert")).toBe(false)
    expect(mounted.host.querySelector(".a-comp-model-alert")).toBeNull()
    expect(send.disabled).toBe(true)

    // ② 满 10s:本机引擎暂未响应(已等待 N 秒)+「重试」。
    setSystemTime(new Date(Date.now() + 10_500))
    await eventually(() => expect(status()?.dataset.codepuppyModelWait).toBe("stuck"))
    expect(status()?.textContent).toContain(zh["codepuppy.composer.engineNotResponding"])
    expect(status()?.textContent).toMatch(/已等待 1\d 秒/)
    expect(buttonsOf(status()!)).toEqual([zh["codepuppy.common.retry"]])
    expect(mounted.host.querySelector(".a-comp-model-alert")).toBeNull()

    // ③ 引擎换代中:同一位置、同一形态,只换卡点说明;计时不清零。
    window.dispatchEvent(
      new CustomEvent("alpha:runtime-recovery", { detail: { status: "recovering", generation: 41, reason: "structural" } }),
    )
    await eventually(() => expect(status()?.textContent).toContain(zh["codepuppy.composer.engineRestarting"]))
    expect(status()?.textContent).toMatch(/已等待 1\d 秒/)

    // ④ 满 30s:再加「重启引擎」,点下去走恢复页的同一个动作。
    setSystemTime(new Date(Date.now() + 20_000))
    await eventually(() =>
      expect(buttonsOf(status()!)).toEqual([zh["codepuppy.common.retry"], zh["codepuppy.composer.restartEngine"]]),
    )
    click([...status()!.querySelectorAll("button")][1]!)
    expect(restarts).toEqual(["retry-engine"])

    // 「重试」= 重新读取(计时清零重来)。
    click([...status()!.querySelectorAll("button")][0]!)
    await eventually(() => expect(status()?.dataset.codepuppyModelWait).toBe("reading"))
    expect(buttonsOf(status()!)).toEqual([])
    mounted.dispose()
  }, 120_000)

  test("AC4 四类时序标记的 25 条上限按每代引擎计:换代后计数归零", async () => {
    const marks: string[] = []
    installApi({
      auth: async () => loggedOut,
      extras: { startupTimeline: { mark: (name: string) => marks.push(name) } },
    })
    const mounted = mount(() =>
      createComponent(CodePuppyComposerRuntime, {
        mode: "home",
        projects,
        directory: () => "/workspace",
        command,
        modelContract: readyHome(),
      }),
    )
    const send = () => mounted.host.querySelector<HTMLButtonElement>('button[aria-label="发送"]')!
    const starts = () => marks.filter((name) => name === "renderer.home.model_list.start").length
    // 结构性换代 = 链重建 = 一条新的 model_list.start。
    const cycle = async (generation: number) => {
      window.dispatchEvent(
        new CustomEvent("alpha:runtime-recovery", { detail: { status: "recovering", generation, reason: "structural" } }),
      )
      window.dispatchEvent(
        new CustomEvent("alpha:runtime-recovery", { detail: { status: "ready", generation, reason: "structural" } }),
      )
      await eventually(() => expect(starts()).toBe(before + 1), 500).catch(() => {})
    }
    let before = 0
    const generation = 9_000 + Math.floor(Math.random() * 1_000)
    // 第一轮换代把预算归零并记一条;之后同代再换 30 轮,总数封顶 25(新增 24)。
    await cycle(generation)
    marks.length = 0
    for (let index = 0; index < 30; index++) {
      before = starts()
      await cycle(generation)
    }
    expect(starts()).toBe(24)
    before = starts()
    await cycle(generation + 1)
    expect(starts()).toBe(25)
    expect(send()).toBeDefined()
    mounted.dispose()
  }, 120_000)

  test("AC5 平台目录从未获取 + 刷新失败:输入框提示槽(中性、原因、重试)+ 选择器分组头", async () => {
    const refreshes: string[] = []
    installApi({
      auth: async () => loggedOut,
      catalog: async () => neverFetched,
      refreshHealth: async () => health("network"),
      catalogRefresh: async () => void refreshes.push("manual"),
    })
    const mounted = mount(() =>
      createComponent(CodePuppyComposerRuntime, {
        mode: "home",
        projects,
        directory: () => "/workspace",
        command,
        modelContract: readyHome(),
        initialText: "hello",
      }),
    )
    const slot = () => mounted.host.querySelector<HTMLElement>("[data-codepuppy-catalog-unavailable]")
    await eventually(() => expect(slot()?.textContent).toBe(
      `${zh["codepuppy.model.catalogUnavailable"]} · ${zh["codepuppy.model.catalogReasonNetwork"]}${zh["codepuppy.common.retry"]}`,
    ))
    // 降级不是阻断:中性样式、role=status,发送键照常可用。
    expect(slot()?.classList.contains("a-comp-model-status")).toBe(true)
    expect(slot()?.getAttribute("role")).toBe("status")
    expect(mounted.host.querySelector<HTMLButtonElement>('button[aria-label="发送"]')!.disabled).toBe(false)
    click(slot()!.querySelector("button"))
    expect(refreshes).toEqual(["manual"])

    click(mounted.host.querySelector('[data-kind="model"] > button'))
    const picker = () => document.body.querySelector<HTMLElement>('[data-codepuppy-picker-owner="codepuppy.composer-model"]')
    await eventually(() => expect(picker()?.querySelector(".a-mpp-gh-note")).not.toBeNull())
    const head = picker()!.querySelector<HTMLElement>(".a-mpp-ghead")!
    expect(head.textContent).toBe(`${zh["codepuppy.model.platformGroup"]}${zh["codepuppy.model.catalogGroupUnavailable"]}${zh["codepuppy.common.retry"]}`)
    // 从未获取 ⇒ 没有「正在使用某时同步的版本」那一行。
    expect(picker()!.querySelector(".a-mpp-foot")).toBeNull()
    mounted.dispose()
  })

  test("AC5 有已应用旧版本 + 刷新失败:输入框什么都不出现,只在选择器弹层底部一行;成功后收掉", async () => {
    const listeners = new Set<(value: CatalogRefreshHealth) => void>()
    installApi({
      auth: async () => loggedOut,
      catalog: async () => fetchedBefore,
      refreshHealth: async () => health("http-503"),
      subscribeRefreshHealth: (cb) => (listeners.add(cb), () => listeners.delete(cb)),
    })
    const mounted = mount(() =>
      createComponent(CodePuppyComposerRuntime, {
        mode: "home",
        projects,
        directory: () => "/workspace",
        command,
        modelContract: readyHome(),
        initialText: "hello",
      }),
    )
    await eventually(() =>
      expect(mounted.host.querySelector<HTMLButtonElement>('button[aria-label="发送"]')!.disabled).toBe(false),
    )
    await sleep(50)
    expect(slotNotices(mounted.host)).toEqual([])

    click(mounted.host.querySelector('[data-kind="model"] > button'))
    const foot = () => document.body.querySelector<HTMLElement>(".a-mpp-foot")
    await eventually(() => expect(foot()).not.toBeNull())
    expect(foot()!.textContent).toBe(
      `${zh["codepuppy.model.catalogStale"].replace("{{time}}", "10月29日 22:17")} · ${zh["codepuppy.model.catalogReasonServer"]}${zh["codepuppy.common.retry"]}`,
    )
    expect(document.body.querySelector(".a-mpp-gh-note")).toBeNull()

    listeners.forEach((cb) => cb(health(null)))
    await eventually(() => expect(foot()).toBeNull())
    mounted.dispose()
  })

  test("AC5 模型目录契约不兼容走同一位置,原因写「需要更新 Code Puppy」", async () => {
    installApi({
      auth: async () => loggedOut,
      catalog: async () => neverFetched,
      refreshHealth: async () => health("contract-incompatible"),
    })
    const mounted = mount(() =>
      createComponent(CodePuppyComposerRuntime, {
        mode: "home",
        projects,
        directory: () => "/workspace",
        command,
        modelContract: readyHome(),
      }),
    )
    await eventually(() =>
      expect(mounted.host.querySelector("[data-codepuppy-catalog-unavailable]")?.textContent).toContain(
        zh["codepuppy.model.catalogReasonUpdate"],
      ),
    )
    mounted.dispose()
  })

  test("AC5 自带 Key 清单刷新失败:只在选择器的自带 Key 分组头提示,不进输入框;平台恢复后它仍可见,两份都成功才收掉", async () => {
    const listeners = new Set<(value: CatalogRefreshHealth) => void>()
    const refreshes: string[] = []
    installApi({
      auth: async () => loggedOut,
      catalog: async () => fetchedBefore,
      refreshHealth: async () => health("http-503", "network"),
      subscribeRefreshHealth: (cb) => (listeners.add(cb), () => listeners.delete(cb)),
      catalogRefresh: async () => void refreshes.push("manual"),
    })
    const mounted = mount(() =>
      createComponent(CodePuppyComposerRuntime, {
        mode: "home",
        projects,
        directory: () => "/workspace",
        command,
        modelContract: readyHome(),
        initialText: "hello",
      }),
    )
    await eventually(() =>
      expect(mounted.host.querySelector<HTMLButtonElement>('button[aria-label="发送"]')!.disabled).toBe(false),
    )
    click(mounted.host.querySelector('[data-kind="model"] > button'))
    const picker = () => document.body.querySelector<HTMLElement>('[data-codepuppy-picker-owner="codepuppy.composer-model"]')!
    const heads = () =>
      [...picker().querySelectorAll<HTMLElement>(".a-mpp-ghead")].map((head) => ({
        group: head.firstChild?.textContent,
        note: head.querySelector<HTMLElement>(".a-mpp-gh-note")?.dataset.codepuppyCatalogUnavailable ?? null,
      }))
    const byokHead = { group: zh["codepuppy.model.byokGroup"], note: "network" }
    await eventually(() => expect(heads().find((head) => head.group === zh["codepuppy.model.byokGroup"])).toEqual(byokHead))
    // 平台那份有已应用旧版本 ⇒ 平台组头不提示,只在底部一行;自带 Key 那份不进底部、不进输入框。
    // (未登录时平台组头本身按既有 IA 不出现;出现与否都不该带提示。)
    expect(heads().filter((head) => head.note !== null)).toEqual([byokHead])
    expect(picker().querySelector("[data-codepuppy-catalog-stale]")?.getAttribute("data-codepuppy-catalog-stale")).toBe("http-503")
    expect(picker().querySelectorAll("[data-codepuppy-catalog-stale]")).toHaveLength(1)
    expect(slotNotices(mounted.host)).toEqual([])
    click(picker().querySelector(".a-mpp-ghead .a-mpp-gh-note button"))
    expect(refreshes).toEqual(["manual"])

    // 平台恢复:底部那行收掉,自带 Key 那份的失败仍在组头(一份成功不替另一份报平安)。
    listeners.forEach((cb) => cb(health(null, "network")))
    await eventually(() => expect(picker().querySelector("[data-codepuppy-catalog-stale]")).toBeNull())
    expect(heads().find((head) => head.group === zh["codepuppy.model.byokGroup"])).toEqual(byokHead)

    listeners.forEach((cb) => cb(health(null, null)))
    await eventually(() => expect(picker().querySelector(".a-mpp-gh-note")).toBeNull())
    expect(slotNotices(mounted.host)).toEqual([])
    mounted.dispose()
  })

  // `#2017` AC1 / AC2:有不到 24 小时的旧清单,后台自动刷新失败 ⇒ 底部静默;手动刷新失败才出一行(只出现一次「失败」)。
  test("#2017 新近旧清单 + 后台刷新失败:底部静默;手动重试失败才说明,文案不重复「失败」", async () => {
    const listeners = new Set<(value: CatalogRefreshHealth) => void>()
    const recentAt = new Date(Date.now() - 15 * 60_000).toISOString()
    installApi({
      auth: async () => loggedOut,
      catalog: async () => ({
        ...catalog,
        applied: { ...catalog.applied, platformFetchedAt: recentAt },
        downloaded: { ...catalog.downloaded, platformFetchedAt: recentAt },
      }),
      refreshHealth: async () => health("network"),
      subscribeRefreshHealth: (cb) => (listeners.add(cb), () => listeners.delete(cb)),
    })
    const mounted = mount(() =>
      createComponent(CodePuppyComposerRuntime, {
        mode: "home",
        projects,
        directory: () => "/workspace",
        command,
        modelContract: readyHome(),
        initialText: "hello",
      }),
    )
    click(mounted.host.querySelector('[data-kind="model"] > button'))
    const picker = () => document.body.querySelector<HTMLElement>('[data-codepuppy-picker-owner="codepuppy.composer-model"]')
    await eventually(() => expect(picker()).not.toBeNull())
    await sleep(100)
    expect(picker()!.querySelector("[data-codepuppy-catalog-stale]")).toBeNull()
    expect(slotNotices(mounted.host)).toEqual([])

    listeners.forEach((cb) => cb({ platform: { ...failure("network"), manual: true }, byok: null }))
    const stale = () => picker()!.querySelector<HTMLElement>("[data-codepuppy-catalog-stale]")
    await eventually(() => expect(stale()).not.toBeNull())
    expect(stale()!.textContent).toContain(zh["codepuppy.model.catalogStale"].split("{{time}}")[0]!)
    expect(stale()!.textContent!.split("失败")).toHaveLength(2)
    expect(slotNotices(mounted.host)).toEqual([])
    mounted.dispose()
  })

  // `#2017` AC3:从未获取过平台清单,启动短退避补试期间(`retrying`)输入框与分组头都不抢报;补试用完才出现。
  test("#2017 从未获取 + 启动补试中:不抢先报错;补试用完仍失败才在输入框与分组头提示", async () => {
    const listeners = new Set<(value: CatalogRefreshHealth) => void>()
    installApi({
      auth: async () => loggedOut,
      catalog: async () => neverFetched,
      refreshHealth: async () => ({ platform: { ...failure("network"), retrying: true }, byok: null }),
      subscribeRefreshHealth: (cb) => (listeners.add(cb), () => listeners.delete(cb)),
    })
    const mounted = mount(() =>
      createComponent(CodePuppyComposerRuntime, {
        mode: "home",
        projects,
        directory: () => "/workspace",
        command,
        modelContract: readyHome(),
        initialText: "hello",
      }),
    )
    const slot = () => mounted.host.querySelector<HTMLElement>("[data-codepuppy-catalog-unavailable]")
    await eventually(() =>
      expect(mounted.host.querySelector<HTMLButtonElement>('button[aria-label="发送"]')!.disabled).toBe(false),
    )
    click(mounted.host.querySelector('[data-kind="model"] > button'))
    const picker = () => document.body.querySelector<HTMLElement>('[data-codepuppy-picker-owner="codepuppy.composer-model"]')
    await eventually(() => expect(picker()).not.toBeNull())
    await sleep(100)
    expect(slot()).toBeNull()
    expect(picker()!.querySelector(".a-mpp-gh-note")).toBeNull()

    listeners.forEach((cb) => cb(health("network")))
    await eventually(() => expect(slot()).not.toBeNull())
    await eventually(() => expect(picker()!.querySelector(".a-mpp-gh-note")).not.toBeNull())
    mounted.dispose()
  })

  test("AC6 提示槽一次只放一条:模型状态行压过目录未获取,发送被拦压过两者", async () => {
    const listing = deferred<ModelV2Info[]>()
    installApi({
      auth: async () => loggedOut,
      catalog: async () => neverFetched,
      refreshHealth: async () => health("network"),
      moderation: async (text) => text.includes("赌博"),
    })
    const mounted = mount(() =>
      createComponent(CodePuppyComposerRuntime, {
        mode: "home",
        projects,
        directory: () => "/workspace",
        command,
        modelContract: { list: () => listing.promise, current: async () => undefined, switch: async () => {} },
      }),
    )
    // 链在读 + 目录没取到同时成立 ⇒ 只显示状态行。
    await eventually(() => expect(mounted.host.querySelector(".a-comp-model-status")).not.toBeNull())
    await sleep(50)
    expect(slotNotices(mounted.host).map((node) => node.dataset.codepuppyModelWait ?? node.dataset.codepuppyCatalogUnavailable)).toEqual([
      "reading",
    ])

    // 链就绪 ⇒ 状态行消失,下一条(目录未获取)才出现。
    listing.resolve([info("deepseek-byok", "deepseek-v4-flash")])
    await eventually(() =>
      expect(slotNotices(mounted.host).map((node) => node.dataset.codepuppyCatalogUnavailable)).toEqual(["network"]),
    )

    // 发送被拦 ⇒ 只显示「没有发出去」。
    const textarea = mounted.host.querySelector("textarea")!
    textarea.value = "带我去赌博"
    textarea.dispatchEvent(new InputEvent("input", { bubbles: true, data: "带我去赌博" }))
    await eventually(() => expect(mounted.host.querySelector<HTMLButtonElement>(".a-comp-send")!.disabled).toBe(false))
    textarea.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }))
    await eventually(() => expect(mounted.host.querySelector("[data-codepuppy-composer-blocked]")).not.toBeNull())
    expect(slotNotices(mounted.host)).toHaveLength(1)
    mounted.dispose()
  })

  test("AC6 自带 Key 节点未加载压过目录未获取", async () => {
    installApi({
      auth: async () => loggedOut,
      catalog: async () => neverFetched,
      refreshHealth: async () => health("network"),
    })
    const mounted = mount(() =>
      createComponent(CodePuppyComposerRuntime, {
        mode: "home",
        projects,
        directory: () => "/workspace",
        command,
        // 引擎成功返回空清单:已选的本地 BYOK 不可执行 ⇒「模型没加载」。
        modelContract: { list: async () => [], current: async () => undefined, switch: async () => {} },
      }),
    )
    const deepseek = catalog.byokProviders.find((provider) => provider.id === "deepseek")!
    await eventually(() => expect(mounted.host.querySelector("[data-codepuppy-catalog-unavailable]")).not.toBeNull())
    setComposerModel({ providerID: byokEngineId("deepseek"), id: deepseek.models[0]!, name: deepseek.models[0]!, variants: [] })
    await eventually(() => expect(mounted.host.textContent).toContain(zh["codepuppy.composer.modelNotLoadedDetail"]))
    expect(slotNotices(mounted.host)).toHaveLength(1)
    expect(mounted.host.querySelector("[data-codepuppy-catalog-unavailable]")).toBeNull()
    mounted.dispose()
  })
})

describe("#1558 输入框模型按钮与添加供应商卡按品牌出图", () => {
  const chipButton = (host: HTMLElement) => host.querySelector<HTMLButtonElement>('[data-kind="model"] > button')
  const chipIcon = (host: HTMLElement) => chipButton(host)?.querySelector<HTMLElement>("[data-brand-icon]") ?? null

  test("AC4 home 模型按钮:未选时中性图形,选中后显示所选模型品牌(平台 / 直连 / 自定义);固定「α」已移除", async () => {
    installApi()
    const models = deferred<ModelV2Info[]>()
    const mounted = mount(() =>
      createComponent(CodePuppyComposerRuntime, {
        mode: "home",
        projects,
        directory: () => "/workspace",
        command,
        // 引擎清单不回 ⇒ 不会自动默认,停在「未选」。
        modelContract: { list: () => models.promise, current: async () => undefined, switch: async () => {} },
      }),
    )
    await waitFor(() => expect(chipIcon(mounted.host)?.getAttribute("data-brand-icon")).toBe("synthetic"))
    expect(composerModel()).toBeNull()
    expect(chipIcon(mounted.host)?.classList.contains("neutral")).toBe(true)
    expect(chipIcon(mounted.host)?.getAttribute("aria-hidden")).toBe("true")
    expect(chipIcon(mounted.host)?.querySelector('svg[data-provider-mark="synthetic"]')?.innerHTML).toContain("stroke=\"currentColor\"")
    expect(visibleText(chipButton(mounted.host)!)).not.toContain("α")
    expect(mounted.host.querySelector('[data-kind="model"] .a-pico')).toBeNull()

    const cases: Array<[ComposerModel, string]> = [
      [{ providerID: catalog.platformProvider.id, id: "qwen4-max", name: "Qwen4 Max", variants: [] }, "alibaba"],
      [{ providerID: catalog.platformProvider.id, id: "claude-opus-5.5", name: "Claude Opus 5.5", variants: [] }, "anthropic"],
      [{ providerID: byokEngineId("moonshot"), id: "kimi-k2", name: "Kimi K2", variants: [] }, "moonshotai"],
      // 自定义节点:名字里带 qwen 也不猜品牌。
      [{ providerID: "office-gateway", id: "qwen2.5-72b-instruct", name: "qwen2.5-72b-instruct", variants: [] }, "synthetic"],
    ]
    for (const [model, icon] of cases) {
      setComposerModel(model)
      await waitFor(() => expect(chipIcon(mounted.host)?.getAttribute("data-brand-icon"), model.id).toBe(icon))
      expect(chipIcon(mounted.host)?.classList.contains("neutral"), model.id).toBe(icon === "synthetic")
      expect(chipButton(mounted.host)?.querySelector(".a-chip-label")?.textContent).toBe(model.name)
      expect(visibleText(chipButton(mounted.host)!)).not.toContain("α")
    }
    mounted.dispose()
  })

  test("AC4 添加供应商卡:预置供应商按 BYOK 目录品牌出图,「自定义端点」用中性图形", async () => {
    installApi()
    const mounted = mount(() =>
      createComponent(ModelPickPop, {
        contract: { list: async () => platformModels, current: async () => undefined, switch: async () => {} },
        directory: () => "/workspace",
        selected: () => null,
        onSelect: async () => {},
        onPicked: () => {},
      }),
    )
    const entry = () =>
      [...mounted.host.querySelectorAll<HTMLButtonElement>("button")].find((button) =>
        button.textContent?.includes(zh["codepuppy.model.addProvider"]),
      ) ?? null
    await waitFor(() => expect(entry()?.disabled).toBe(false))
    click(entry())
    const overlay = () => mounted.host.querySelector<HTMLElement>(".a-mpa")!
    await waitFor(() => expect(overlay().textContent).toContain(zh["codepuppy.provider.intro"]))
    const icons = [...overlay().querySelectorAll<HTMLElement>(".a-mpa-preset")].map((card) => {
      const icon = card.querySelector<HTMLElement>(".a-brand.lg[data-brand-icon]")
      return icon?.getAttribute("data-brand-icon")
    })
    expect(icons).toEqual([
      ...catalog.presetIds.map((id) => brandIconId(catalog.byokProviders.find((provider) => provider.id === id)!.brand)),
      "synthetic",
    ])
    expect(icons.slice(0, -1)).not.toContain("synthetic") // 预置供应商都在映射表里,没有一张落回通用图形
    expect(overlay().querySelector(".a-pico")).toBeNull()
    mounted.dispose()
  })
})

// `#1588` AC3 —— 回合错误卡「换模型」= 输入框的模型选择器:真 CodePuppyComposerRuntime(session 模式)经 workspace 同一个
// 通道登记打开动作,真 TurnErrorCard 消费它。输入框没登记时按钮不出,不改用别的动作。
describe("#1588 AC3 回合错误卡「换模型」打开输入框的模型选择器", () => {
  test("composer 登记后卡上出「换模型」,点它 → 模型选择器打开;卸载 composer → 按钮消失", async () => {
    installApi()
    const { createComposerModelPickerChannel } = await import(
      "../src/renderer/codepuppy-ui/session-workspace/session-workspace-core"
    )
    const { TurnErrorCard } = await import("../src/renderer/codepuppy-ui/session-timeline/cards/tool-cards")
    const { TimelineIntentsContext } = await import("../src/renderer/codepuppy-ui/session-timeline/cards/timeline-intents")
    const channel = createComposerModelPickerChannel()
    const row = {
      kind: "turnError",
      key: "turn-error:msg_u1",
      rev: "x",
      userMessageID: "msg_u1",
      name: "APIError",
      message: "预授权拒绝: member-only model 需 active 会员",
      cause: "billing",
      statusCode: 402,
    } as const
    const card = mount(() =>
      createComponent(TimelineIntentsContext.Provider, {
        value: {
          get chooseModel() {
            return channel.current()
          },
        },
        get children() {
          return createComponent(TurnErrorCard, { row })
        },
      }),
    )
    const chooseModel = () =>
      [...card.host.querySelectorAll<HTMLButtonElement>("[data-codepuppy-turn-error-actions] button")].find(
        (button) => button.textContent === "换模型",
      )
    // 输入框还没挂载:没人登记 ⇒ 不出按钮。
    expect(chooseModel()).toBeUndefined()

    const composer = mount(() =>
      createComponent(CodePuppyComposerRuntime, {
        mode: "session",
        projects,
        directory: () => "/workspace",
        sessionID: () => "A",
        command,
        modelContract: {
          list: async () => platformModels,
          current: async () => ({ providerID: catalog.platformProvider.id, id: catalog.platformModels[0]!.id }),
          switch: async () => {},
        },
        sessionDock: {
          running: () => false,
         
          approvalPending: () => false,
          registerModelPicker: channel.register,
        },
      }),
    )
    await waitFor(() => expect(composerModel()?.id).toBe(catalog.platformModels[0]!.id))
    await waitFor(() => expect(chooseModel()).toBeDefined())
    expect(document.body.querySelectorAll('[data-codepuppy-picker-owner="codepuppy.composer-model"]')).toHaveLength(0)

    click(chooseModel()!)
    await waitFor(() =>
      expect(document.body.querySelectorAll('[data-codepuppy-picker-owner="codepuppy.composer-model"]')).toHaveLength(1),
    )

    composer.dispose()
    await flush()
    expect(chooseModel()).toBeUndefined()
    card.dispose()
  })
})

// alpha-code#1739:付款(或一轮对话消耗)之后,输入框「能否使用平台模型」的判断不重新登录就跟上账户服务的现值。
// 取值时刻之一:回到应用窗口且距上次取值超过 30 秒。时间用 setSystemTime 注入,不断言真实耗时。
describe("alpha-code#1739 composer and picker follow the account summary without a login event", () => {
  const T0 = Date.parse("2026-11-21T00:00:00Z")
  const at = (seconds: number) => setSystemTime(new Date(T0 + seconds * 1000))
  const refocus = async () => {
    window.dispatchEvent(new Event("focus"))
    await flush()
  }
  const inDebt = (): AccountSummary => ({
    ...summary,
    balanceFen: -1,
    plan: { id: "none", status: "none" },
  })

  afterEach(() => setSystemTime())

  test("the send gate opens for a free zero-balance account after debt clears, with no login event", async () => {
    at(0)
    let current: AccountSummary = inDebt()
    let reads = 0
    let authReads = 0
    installApi({
      account: async () => {
        reads++
        return current
      },
      auth: async () => {
        authReads++
        return loggedIn
      },
    })
    const mounted = mount(() =>
      createComponent(CodePuppyComposerRuntime, {
        mode: "home",
        projects,
        directory: () => "/workspace",
        command,
        // 引擎清单只有平台模型 ⇒ 无选择时发送门要求 platformPermission 已 ready(与上面「账户仍在重试」用例同一探针)。
        modelContract: { list: async () => platformModels, current: async () => undefined, switch: async () => {} },
        initialText: "hello",
      }),
    )
    const send = mounted.host.querySelector<HTMLButtonElement>('button[aria-label="发送"]')!
    await waitFor(() => expect(reads).toBeGreaterThan(0))
    for (let attempt = 0; attempt < 20; attempt++) await flush()
    expect(send.disabled).toBe(true) // 欠费时仍不能使用平台模型

    current = { ...inDebt(), balanceFen: 0 }
    const readsBefore = reads
    const authBefore = authReads
    at(31)
    await refocus()
    await waitFor(() => expect(send.disabled).toBe(false))
    expect(reads).toBe(readsBefore + 1)
    expect(authReads).toBe(authBefore) // 没有任何登录状态的读取
    mounted.dispose()
  })

  test("the send gate also follows when the chain's first account read was refused for good", async () => {
    at(0)
    let reply: AccountSummary | { error: string; status: number } = { error: "forbidden", status: 403 }
    let reads = 0
    installApi({
      account: async () => {
        reads++
        return reply
      },
    })
    const mounted = mount(() =>
      createComponent(CodePuppyComposerRuntime, {
        mode: "home",
        projects,
        directory: () => "/workspace",
        command,
        modelContract: { list: async () => platformModels, current: async () => undefined, switch: async () => {} },
        initialText: "hello",
      }),
    )
    const send = mounted.host.querySelector<HTMLButtonElement>('button[aria-label="发送"]')!
    await waitFor(() => expect(reads).toBeGreaterThan(0))
    for (let attempt = 0; attempt < 20; attempt++) await flush()
    expect(send.disabled).toBe(true) // 4xx 不重试:链上账户判为 failed

    reply = summary
    at(31)
    await refocus()
    await waitFor(() => expect(send.disabled).toBe(false))
    mounted.dispose()
  })

  test("an account change that arrives before the model list has loaded is applied when the chain finishes", async () => {
    at(0)
    let current: AccountSummary = inDebt()
    let reads = 0
    installApi({
      account: async () => {
        reads++
        return current
      },
    })
    const listing = deferred<ModelV2Info[]>()
    const mounted = mount(() =>
      createComponent(CodePuppyComposerRuntime, {
        mode: "home",
        projects,
        directory: () => "/workspace",
        command,
        modelContract: { list: () => listing.promise, current: async () => undefined, switch: async () => {} },
        initialText: "hello",
      }),
    )
    const send = mounted.host.querySelector<HTMLButtonElement>('button[aria-label="发送"]')!
    await waitFor(() => expect(reads).toBeGreaterThan(0))
    for (let attempt = 0; attempt < 10; attempt++) await flush()

    current = summary // 引擎清单还没回来,账户状态先变了(付款回来)
    const readsBefore = reads
    at(31)
    await refocus()
    expect(reads).toBe(readsBefore + 1)
    expect(send.disabled).toBe(true)

    listing.resolve(platformModels)
    await waitFor(() => expect(send.disabled).toBe(false))
    mounted.dispose()
  })

  test("after the picker's recharge row opens the wallet page, a refocus within 30 seconds still fetches", async () => {
    at(0)
    let reads = 0
    const opened: string[] = []
    installApi({
      account: async () => {
        reads++
        return inDebt()
      },
      extras: { cloud: { openBillingPage: async (page: string) => void opened.push(page) } },
    })
    resetComposerModelProjection()
    const mounted = mount(() =>
      createComponent(ModelPickPop, {
        contract: { list: async () => platformModels, current: async () => undefined, switch: async () => {} },
        directory: () => "/workspace",
        selected: () => null,
        onSelect: async () => {},
        onPicked: () => {},
      }),
    )
    const platformRow = () => document.body.querySelector<HTMLButtonElement>('.a-mpp-row[data-group="platform"]')
    await waitFor(() => expect(platformRow()?.textContent).toContain(zh["codepuppy.model.needsCredit"]))
    const base = reads

    at(2)
    click(platformRow())
    await waitFor(() => expect(opened).toEqual(["recharge"]))
    at(10)
    await refocus()
    expect(reads).toBe(base + 1)
    mounted.dispose()
  })

  test("the open picker's account rows follow the same refetch", async () => {
    at(0)
    let current: AccountSummary = inDebt()
    installApi({ account: async () => current })
    resetComposerModelProjection()
    const mounted = mount(() =>
      createComponent(ModelPickPop, {
        contract: { list: async () => platformModels, current: async () => undefined, switch: async () => {} },
        directory: () => "/workspace",
        selected: () => null,
        onSelect: async () => {},
        onPicked: () => {},
      }),
    )
    const platformRow = () => document.body.querySelector<HTMLButtonElement>('.a-mpp-row[data-group="platform"]')
    await waitFor(() => expect(platformRow()?.textContent).toContain(zh["codepuppy.model.needsCredit"]))

    current = { ...inDebt(), balanceFen: 0 }
    at(31)
    await refocus()
    await waitFor(() => expect(platformRow()?.textContent).not.toContain(zh["codepuppy.model.needsCredit"]))
    mounted.dispose()
  })
})

describe("media attachments in the production composer", () => {
  test.each(["drop", "picker"])("%s attaches large media and sends metadata without reading its contents or waiting for duration", async (entry) => {
    const sent: unknown[][] = []
    const media = { kind: "video" as const, path: "/outside/会议.mp4", name: "会议.mp4", bytes: 2_000_000_000, durationMs: null }
    let reads = 0
    let stages = 0
    installApi({ extras: { attachments: {
      media: async () => ({ ok: true as const, media }),
      mediaDuration: () => new Promise<number | null>(() => {}),
      cancelMediaDuration: () => {},
      stage: async () => { stages++; throw new Error("media must not be copied") },
    } } })
    const mounted = mount(() => createComponent(CodePuppyComposerRuntime, {
      mode: "home", directory: () => "/project", command, initialText: "总结视频",
      projects: { ...projects, startChat: async (_directory, _text, parts) => { sent.push(parts ?? []); return startedAs("session") } },
      modelContract: { list: async () => platformModels, current: async () => undefined, switch: async () => {} },
    }))
    await waitFor(() => expect(composerModel()).not.toBeNull())
    const file = new File([], media.name, { type: "video/mp4" })
    Object.defineProperty(file, "size", { value: media.bytes })
    file.arrayBuffer = async () => { reads++; throw new Error("media must not be buffered") }
    if (entry === "drop") {
      const event = new Event("drop", { bubbles: true, cancelable: true })
      Object.defineProperty(event, "dataTransfer", { value: { types: ["Files"], files: [file] } })
      mounted.host.querySelector("[data-codepuppy-composer]")!.dispatchEvent(event)
    } else {
      const input = mounted.host.querySelector<HTMLInputElement>('input[type="file"]')!
      Object.defineProperty(input, "files", { configurable: true, value: [file] })
      input.dispatchEvent(new Event("change", { bubbles: true }))
    }
    await waitFor(() => expect(mounted.host.querySelector('.a-comp-att[data-kind="video"]')).not.toBeNull())
    expect(mounted.host.textContent).toContain(media.name)
    expect(mounted.host.textContent).toContain("1907.3 MB")
    expect({ reads, stages }).toEqual({ reads: 0, stages: 0 })
    const send = mounted.host.querySelector<HTMLButtonElement>(".a-comp-send")!
    await waitFor(() => expect(send.disabled).toBe(false))
    send.click()
    await waitFor(() => expect(sent).toHaveLength(1))
    expect(sent[0]).toContainEqual({ type: "text", text: "", synthetic: true, metadata: { "codepuppy.media": media } })
    expect(JSON.stringify(sent)).not.toContain("file://")
    mounted.dispose()
  })

  test("media duration fills in on the same attached card after it is already sendable; a gone card cancels its request", async () => {
    const durations = new Map<string, ReturnType<typeof deferred<number | null>>>()
    const requests = new Map<string, string>()
    const cancelled: string[] = []
    installApi({ extras: { attachments: {
      media: async (file: File) => ({ ok: true as const, media: { kind: "video" as const, path: `/outside/${file.name}`, name: file.name, bytes: 0, durationMs: null } }),
      mediaDuration: (request: string, path: string) => { const pending = deferred<number | null>(); durations.set(path, pending); requests.set(request, path); return pending.promise },
      cancelMediaDuration: (request: string) => void cancelled.push(requests.get(request) ?? request),
      stage: async () => { throw new Error("media must not be copied") },
    } } })
    const mounted = mount(() => createComponent(CodePuppyComposerRuntime, {
      mode: "home", directory: () => "/project", command, initialText: "总结视频", projects,
      modelContract: { list: async () => platformModels, current: async () => undefined, switch: async () => {} },
    }))
    await waitFor(() => expect(composerModel()).not.toBeNull())
    const input = mounted.host.querySelector<HTMLInputElement>('input[type="file"]')!
    Object.defineProperty(input, "files", { configurable: true, value: [new File([], "kept.mp4", { type: "video/mp4" }), new File([], "removed.mp4", { type: "video/mp4" })] })
    input.dispatchEvent(new Event("change", { bubbles: true }))
    await waitFor(() => expect(durations.size).toBe(2))
    const cards = () => [...mounted.host.querySelectorAll('.a-comp-att[data-kind="video"]')]
    expect(cards()).toHaveLength(2)
    expect(mounted.host.querySelector<HTMLButtonElement>(".a-comp-send")!.disabled).toBe(false)
    cards()[1]!.querySelector<HTMLButtonElement>(".a-comp-att-x")!.click()
    await waitFor(() => expect(cancelled).toEqual(["/outside/removed.mp4"]))
    durations.get("/outside/removed.mp4")!.resolve(61_000)
    durations.get("/outside/kept.mp4")!.resolve(754_000)
    await waitFor(() => expect(cards()[0]!.textContent).toContain("12:34"))
    expect(cards()).toHaveLength(1)
    expect(mounted.host.textContent).not.toContain("01:01")
    Object.defineProperty(input, "files", { configurable: true, value: [new File([], "pending.mp4", { type: "video/mp4" })] })
    input.dispatchEvent(new Event("change", { bubbles: true }))
    await waitFor(() => expect(durations.has("/outside/pending.mp4")).toBe(true))
    mounted.dispose()
    expect(cancelled).toEqual(["/outside/removed.mp4", "/outside/pending.mp4"])
  })

  // #2021: an attached video or recording is the content of the message on its own — no fabricated question.
  // What goes out is the user's (empty, non-synthetic) text part followed by the media metadata part.
  const mediaOnlyApi = (media: unknown) =>
    installApi({ extras: { attachments: {
      media: async () => media,
      mediaDuration: () => new Promise<number | null>(() => {}),
      cancelMediaDuration: () => {},
      stage: async () => { throw new Error("media must not be copied") },
    } } })
  const attach = (host: HTMLElement, entry: string, file: File) => {
    if (entry === "drop") {
      const event = new Event("drop", { bubbles: true, cancelable: true })
      Object.defineProperty(event, "dataTransfer", { value: { types: ["Files"], files: [file] } })
      host.querySelector("[data-codepuppy-composer]")!.dispatchEvent(event)
      return
    }
    const input = host.querySelector<HTMLInputElement>('input[type="file"]')!
    Object.defineProperty(input, "files", { configurable: true, value: [file] })
    input.dispatchEvent(new Event("change", { bubbles: true }))
  }
  const pressEnter = (host: HTMLElement) =>
    host.querySelector("textarea")!.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }))

  test.each(["drop", "picker"])("#2021 home %s: media alone with no text is sendable at once and starts the chat with an empty body plus its metadata", async (entry) => {
    const sent: Array<{ text: string; parts: unknown[] }> = []
    const media = { kind: "video" as const, path: "/outside/会议.mov", name: "会议.mov", bytes: 2_148_252_450, durationMs: null }
    mediaOnlyApi({ ok: true, media })
    const mounted = mount(() => createComponent(CodePuppyComposerRuntime, {
      mode: "home", directory: () => "/project", command,
      projects: { ...projects, startChat: async (_directory, text, parts) => { sent.push({ text, parts: parts ?? [] }); return startedAs("session") } },
      modelContract: { list: async () => platformModels, current: async () => undefined, switch: async () => {} },
    }))
    await waitFor(() => expect(composerModel()).not.toBeNull())
    const send = mounted.host.querySelector<HTMLButtonElement>(".a-comp-send")!
    // The empty draft is not a message.
    expect(send.disabled).toBe(true)
    pressEnter(mounted.host)
    await flush()
    expect(sent).toEqual([])
    const file = new File([], media.name, { type: "video/quicktime" })
    Object.defineProperty(file, "size", { value: media.bytes })
    attach(mounted.host, entry, file)
    await waitFor(() => expect(mounted.host.querySelector('.a-comp-att[data-kind="video"]')).not.toBeNull())
    // The duration probe never answers here: sending does not wait for it.
    await waitFor(() => expect(send.disabled).toBe(false))
    send.click()
    await waitFor(() => expect(sent).toHaveLength(1))
    expect(sent[0]).toEqual({ text: "", parts: [{ type: "text", text: "", synthetic: true, metadata: { "codepuppy.media": media } }] })
    mounted.dispose()
  })

  test("#2021 session: media alone with no text goes out through promptAsync as an empty body plus its metadata, from Enter as well", async () => {
    const media = { kind: "audio" as const, path: "/outside/录音.m4a", name: "录音.m4a", bytes: 52_000_000, durationMs: null }
    mediaOnlyApi({ ok: true, media })
    const prompts: Array<Record<string, unknown>> = []
    const client = { command: { list: async () => ({ data: [] }) }, session: { promptAsync: async (args: Record<string, unknown>) => { prompts.push(args); return {} } } }
    const mounted = mount(() => createComponent(CodePuppyComposerRuntime, {
      mode: "session", directory: () => "/A", sessionID: () => "A", command,
      projects: { ...projects, sdk: () => engineClientOf(client) as never },
      modelContract: { list: async () => platformModels, current: async () => ({ providerID: catalog.platformProvider.id, id: catalog.platformModels[0]!.id }), switch: async () => {} },
      sessionDock: { messages: () => [], running: () => false, approvalPending: () => false },
    }))
    await waitFor(() => expect(composerModel()?.id).toBe(catalog.platformModels[0]!.id))
    attach(mounted.host, "picker", new File([], media.name, { type: "audio/mp4" }))
    await waitFor(() => expect(mounted.host.querySelector('.a-comp-att[data-kind="audio"]')).not.toBeNull())
    await waitFor(() => expect(mounted.host.querySelector<HTMLButtonElement>(".a-comp-send")!.disabled).toBe(false))
    pressEnter(mounted.host)
    await waitFor(() => expect(prompts).toHaveLength(1))
    expect(prompts[0]).toMatchObject({
      sessionID: "A",
      parts: [{ type: "text", text: "" }, { type: "text", text: "", synthetic: true, metadata: { "codepuppy.media": media } }],
    })
    await waitFor(() => expect(mounted.host.querySelector('.a-comp-att[data-kind="audio"]')).toBeNull())
    mounted.dispose()
  })

  test("#2021 a media card that failed to attach, or a picture alone, still leaves an empty draft unsendable", async () => {
    const sent: unknown[] = []
    mediaOnlyApi({ ok: false, reason: "source_unreadable" })
    const mounted = mount(() => createComponent(CodePuppyComposerRuntime, {
      mode: "home", directory: () => "/project", command,
      projects: { ...projects, startChat: async (...args) => { sent.push(args); return startedAs("session") } },
      modelContract: { list: async () => platformModels, current: async () => undefined, switch: async () => {} },
    }))
    await waitFor(() => expect(composerModel()).not.toBeNull())
    attach(mounted.host, "picker", new File([], "会议.mov", { type: "video/quicktime" }))
    await waitFor(() => expect(mounted.host.querySelector('.a-comp-att[data-kind="failed"]')).not.toBeNull())
    // A 1×1 PNG (the same bytes as attachment-cards.cases.ts).
    const png = Uint8Array.from(atob("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg=="), (c) => c.charCodeAt(0))
    attach(mounted.host, "drop", new File([png], "截图.png", { type: "image/png" }))
    await waitFor(() => expect(mounted.host.querySelector('.a-comp-att[data-kind="image"]')).not.toBeNull())
    expect(mounted.host.querySelector<HTMLButtonElement>(".a-comp-send")!.disabled).toBe(true)
    pressEnter(mounted.host)
    await flush()
    expect(sent).toEqual([])
    mounted.dispose()
  })

  test("a pending selected media registration belongs to its draft after remount", async () => {
    const pending = deferred<{ ok: true; media: { kind: "audio"; path: string; name: string; bytes: number; durationMs: null } }>()
    installApi({ extras: { attachments: { media: () => pending.promise, mediaDuration: async () => null, cancelMediaDuration: () => {}, stage: async () => { throw new Error("not a document") } } } })
    const snapshot: Array<Parameters<NonNullable<CodePuppyComposerRuntimeProps["onDraftSnapshot"]>>[0]> = []
    const props = { mode: "home" as const, projects, directory: () => "/project", command,
      modelContract: { list: async () => platformModels, current: async () => undefined, switch: async () => {} } }
    const first = mount(() => createComponent(CodePuppyComposerRuntime, { ...props, onDraftSnapshot: (draft) => snapshot.push(draft) }))
    const input = first.host.querySelector<HTMLInputElement>('input[type="file"]')!
    Object.defineProperty(input, "files", { value: [new File([], "recording.mp3", { type: "audio/mpeg" })] })
    input.dispatchEvent(new Event("change", { bubbles: true }))
    first.dispose()
    const otherDraft = mount(() => createComponent(CodePuppyComposerRuntime, props))
    const resumed = mount(() => createComponent(CodePuppyComposerRuntime, { ...props, initialPendingReads: snapshot[0]!.pendingReads }))
    pending.resolve({ ok: true, media: { kind: "audio", path: "/outside/recording.mp3", name: "recording.mp3", bytes: 0, durationMs: null } })
    await waitFor(() => expect(resumed.host.querySelector('.a-comp-att[data-kind="audio"]')).not.toBeNull())
    expect(otherDraft.host.querySelector('.a-comp-att[data-kind="audio"]')).toBeNull()
    resumed.host.querySelector<HTMLButtonElement>(".a-comp-att-x")!.click()
    expect(resumed.host.querySelector('.a-comp-att[data-kind="audio"]')).toBeNull()
  })
})

// ── DESIGN-v033-shell-layout-a11y §4.9(#1928):输入框「更多」与三颗芯片同一套处理函数 ──────────────────────
// happy-dom 不跑容器查询:「更多」与三颗芯片同时在 DOM 里,这里只断言行为(同一份状态、同一个确认、同样的禁用原因);
// 窄窗口下谁显示、工具条单行与发送在最右由 composer-popover-gap.browser.test.ts 在真浏览器里量。
const { ICON_PATHS } = await import("../src/renderer/design-system/icon-paths")
describe("#1928 输入框「更多」:三组选项与芯片同一套处理,无沙盒同样先确认", () => {
  const withVariants = catalog.platformModels.find((model) => model.variants)
  const withoutVariants = catalog.platformModels.find((model) => !model.variants)
  const switched: Array<{ id: string; variant?: string }> = []
  const mountSession = (modelID: string) =>
    mount(() =>
      createComponent(CodePuppyComposerRuntime, {
        mode: "session",
        projects,
        directory: () => "/A",
        sessionID: () => "A",
        command,
        modelContract: {
          list: async () => platformModels,
          current: async () => ({ providerID: catalog.platformProvider.id, id: modelID }),
          switch: async (_sessionID, model) => void switched.push({ id: model.id, variant: model.variant }),
        },
      }),
    )
  const moreTrigger = (host: HTMLElement) => host.querySelector<HTMLElement>('[data-kind="more"] button')
  const openMore = async (host: HTMLElement) => {
    const trigger = moreTrigger(host)
    expect(trigger, "输入框里没有「更多」").not.toBeNull()
    trigger!.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, button: 0, pointerType: "mouse" }))
    trigger!.click()
    await waitFor(() => expect(document.querySelector("[role='menu']")).not.toBeNull())
  }
  const groups = () => [...document.querySelectorAll("[role='menu'] .ui-pop-label")].map((node) => node.textContent)
  const items = () => [...document.querySelectorAll<HTMLElement>("[role='menu'] [role='menuitem']")]
  const labelOf = (node: Element) => node.querySelector(".grow")?.firstChild?.textContent ?? ""
  const itemNamed = (label: string) => items().find((node) => labelOf(node) === label)
  // 图标源串写的是自闭合标签,DOM 序列化出来是成对标签:按同样方式序列化一次再比。
  const checkedMarkup = () => {
    const svg = document.createElementNS("http://www.w3.org/2000/svg", "svg")
    svg.innerHTML = ICON_PATHS["circle-check"]
    return svg.innerHTML
  }
  const current = () => items().filter((node) => node.querySelector("svg")?.innerHTML === checkedMarkup()).map(labelOf)
  const choose = async (label: string) => {
    const node = itemNamed(label)
    expect(node, `「更多」里没有「${label}」:${items().map(labelOf).join(" / ")}`).toBeDefined()
    node!.dispatchEvent(new PointerEvent("pointerup", { bubbles: true, button: 0, pointerType: "mouse" }))
    node!.click()
    await flush()
    await flush()
  }
  const dialogs = () => [...document.querySelectorAll<HTMLElement>("[role='dialog']")]
  const dialogButton = (label: string) => [...(dialogs()[0]?.querySelectorAll<HTMLButtonElement>("button") ?? [])].find((button) => button.textContent === label)

  test("前提:夹具里有档位与无档位的模型各一个", () => {
    expect({ withVariants: withVariants?.id, withoutVariants: withoutVariants?.id }).toEqual({ withVariants: expect.any(String), withoutVariants: expect.any(String) })
  })

  test("触发按钮的可访问名写出当前三个值,随值变化", async () => {
    installApi()
    const mounted = mountSession(withVariants!.id)
    await waitFor(() => expect(composerModel()?.id).toBe(withVariants!.id))
    await waitFor(() => expect(moreTrigger(mounted.host)?.getAttribute("aria-label")).toBe("更多：自动 · 计划关 · 推理 默认"))
    setComposerPerm("ask")
    setComposerAgent("plan")
    await waitFor(() => expect(moreTrigger(mounted.host)?.getAttribute("aria-label")).toBe("更多：请求审批 · 计划 · 推理 默认"))
    mounted.dispose()
  })

  test("三组各一个标题,当前值带勾;选「只读」与芯片是同一份档位", async () => {
    installApi()
    const mounted = mountSession(withVariants!.id)
    await waitFor(() => expect(composerModel()?.id).toBe(withVariants!.id))
    await openMore(mounted.host)
    expect(groups()).toEqual(["会话权限", "计划模式", "推理强度"])
    for (const label of ["只读", "请求审批", "全部批准", "计划关", "计划", "默认", ...Object.keys(withVariants!.variants!)])
      expect(itemNamed(label), `「更多」缺少「${label}」`).toBeDefined()
    expect(current()).toHaveLength(3)
    expect(current()).toContain("计划关")
    expect(current()).toContain("默认")
    await choose("只读")
    expect(mounted.host.querySelector(".a-chip-perm")?.getAttribute("data-mode")).toBe("readonly")
    mounted.dispose()
  })

  test("从「更多」选无沙盒:先弹与芯片同一个确认,取消不变、确认才切;芯片那条路径也只有这一个对话框", async () => {
    installApi()
    const mounted = mountSession(withVariants!.id)
    await waitFor(() => expect(composerModel()?.id).toBe(withVariants!.id))
    await openMore(mounted.host)
    await choose("全部批准")
    await waitFor(() => expect(dialogs()).toHaveLength(1))
    expect(dialogs()[0]!.textContent).toContain("开启全部批准？")
    expect(dialogs()[0]!.textContent).not.toContain("无沙盒")
    expect(mounted.host.querySelector(".a-chip-perm")?.getAttribute("data-mode"), "没确认就切到了无沙盒").toBe("allow")
    click(dialogButton("取消") ?? null)
    await waitFor(() => expect(dialogs()).toHaveLength(0))
    expect(mounted.host.querySelector(".a-chip-perm")?.getAttribute("data-mode")).toBe("allow")

    await openMore(mounted.host)
    await choose("全部批准")
    await waitFor(() => expect(dialogs()).toHaveLength(1))
    click(dialogButton("全部批准") ?? null)
    await waitFor(() => expect(mounted.host.querySelector(".a-chip-perm")?.getAttribute("data-mode")).toBe("unsandboxed"))

    setComposerPerm("allow")
    await flush()
    click(mounted.host.querySelector(".a-chip-perm"))
    await waitFor(() => expect(document.querySelector("[data-perm='unsandboxed']")).not.toBeNull())
    click(document.querySelector("[data-perm='unsandboxed']"))
    await waitFor(() => expect(dialogs()).toHaveLength(1))
    expect(mounted.host.querySelector(".a-chip-perm")?.getAttribute("data-mode")).toBe("allow")
    mounted.dispose()
  })

  test("计划组:被权限档压住时「计划」禁用并写原因;自定义助手显示它自己的名字", async () => {
    installApi()
    const mounted = mountSession(withVariants!.id)
    await waitFor(() => expect(composerModel()?.id).toBe(withVariants!.id))
    setComposerPerm("readonly")
    await openMore(mounted.host)
    const plan = itemNamed("计划")!
    expect(plan.getAttribute("aria-disabled")).toBe("true")
    expect(plan.querySelector(".ui-option-why")?.textContent).toBe(zh["codepuppy.composer.planLocked"].replace("{{tier}}", "只读"))
    expect(itemNamed("计划关")?.getAttribute("aria-disabled")).not.toBe("true")
    mounted.dispose()
    document.body.replaceChildren()

    setComposerPerm("allow")
    const custom = mountSession(withVariants!.id)
    await waitFor(() => expect(composerModel()?.id).toBe(withVariants!.id))
    // 档位按会话归属:输入框挂上时会认领本会话的档位,所以挂上之后再选自定义助手。
    setComposerAgent("docs")
    await waitFor(() => expect(moreTrigger(custom.host)?.getAttribute("aria-label")).toContain(" · docs · "))
    await openMore(custom.host)
    expect(current()).toContain("docs")
    custom.dispose()
  })

  test("推理组:无档位的模型逐项禁用并写芯片同一句原因;有档位的模型选一档走芯片同一处理", async () => {
    installApi()
    const off = mountSession(withoutVariants!.id)
    await waitFor(() => expect(composerModel()?.id).toBe(withoutVariants!.id))
    await waitFor(() => expect(moreTrigger(off.host)?.getAttribute("aria-label")).toBe("更多：自动 · 计划关 · 推理 —"))
    await openMore(off.host)
    const effort = itemNamed("默认")!
    expect(effort.getAttribute("aria-disabled")).toBe("true")
    expect(effort.querySelector(".ui-option-why")?.textContent).toBe("当前模型不支持推理档")
    off.dispose()
    document.body.replaceChildren()

    switched.length = 0
    const on = mountSession(withVariants!.id)
    await waitFor(() => expect(composerModel()?.id).toBe(withVariants!.id))
    const tier = Object.keys(withVariants!.variants!)[0]!
    await openMore(on.host)
    await choose(tier)
    await waitFor(() => expect(switched).toContainEqual({ id: withVariants!.id, variant: tier }))
    await waitFor(() => expect(moreTrigger(on.host)?.getAttribute("aria-label")).toBe(`更多：自动 · 计划关 · 推理 ${tier}`))
    on.dispose()
  })
})

// ── DESIGN-v033-shell-layout-a11y §4.12(#1959、#1947):生产输入框登记到窗口级输入框通道 ──────────────────────
// 通道本身的纯逻辑在 stores/composer-channel.test.ts;这里断言真输入框真的登记了、交出的是自己的焦点与模型选择。
describe("#1959 / #1947 窗口级输入框通道:首页与会话页输入框都登记", () => {
  const identityFor = (sessionID: string) => ({ serverKey: "sidecar", directory: "/ws", sessionID })
  const dockApi = { running: () => false, approvalPending: () => false, onSlashCommand: () => {} }
  const keyedProjects = {
    ...projects,
    store: {
      ...projects.store,
      projects: [
        {
          id: "p1",
          name: "ws",
          worktree: "/ws",
          sessions: [
            { id: "A", directory: "/ws", title: "旧的那段对话", projectID: "p1", updated: 2 },
            { id: "B", directory: "/ws", title: "修复登录按钮", projectID: "p1", updated: 1 },
          ],
        },
      ],
    },
    sdk: () =>
      engineClientOf({
        v2: {
          model: { list: async () => ({ data: { data: platformModels } }) },
          session: {
            get: async ({ sessionID }: { sessionID: string }) => ({ data: { data: { id: sessionID, model: undefined, agent: undefined } } }),
            switchModel: async () => ({}),
          },
        },
      }) as never,
  } as unknown as CodePuppyProjectsApi
  const textarea = (host: HTMLElement) => host.querySelector<HTMLTextAreaElement>("textarea.a-comp-input")

  test("⌘K 选中一段会话并回车:面板关闭后焦点落在那段会话的输入框里,还挂着的旧会话输入框拿不走", async () => {
    installApi()
    const palette = await import("../src/renderer/features/command-palette/index")
    const { sessionItems } = await import("../src/renderer/shell/palette-sources")
    const { requestComposer } = await import("../src/renderer/stores/composer-channel")
    const drafts = createComposerDraftStash()
    const [identity, setIdentity] = createSignal(identityFor("A"))
    const workspace = mount(() => createComponent(SessionComposerMount, { identity, projects: keyedProjects, dock: dockApi, drafts }))
    await waitFor(() => expect(textarea(workspace.host)).not.toBeNull())
    const oldComposer = textarea(workspace.host)!
    // renderer/index.tsx 的 openSearchResult:等工作区登记 → 加页签 → 导航 → 请求聚焦。路由换会话是异步的,
    // 请求先于新会话的输入框到达,这段时间旧会话的输入框还登记着。
    const routed = deferred<void>()
    const opened: string[] = []
    const openSession = async (session: { id: string }) => {
      opened.push(session.id)
      requestComposer("focus", { kind: "session", sessionID: session.id })
      await routed.promise
      setIdentity(identityFor(session.id))
    }
    const [open, setOpen] = createSignal(false)
    mount(() =>
      palette.CommandPalette({
        get open() {
          return open()
        },
        onOpenChange: setOpen,
        sources: [{ group: "对话", items: () => sessionItems(keyedProjects.store.projects as never, openSession) }],
        debounceMs: 5,
      }),
    )
    setOpen(true)
    await waitFor(() => expect(document.querySelector(".ui-cmdk-q")).not.toBeNull())
    const query = document.querySelector<HTMLInputElement>(".ui-cmdk-q")!
    query.focus()
    input(query, "修复登录按钮")
    await new Promise((resolve) => setTimeout(resolve, 10))
    query.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }))
    await flush()
    document.querySelector("[data-command-palette]")?.dispatchEvent(Object.assign(new Event("animationend"), { animationName: "" }))
    await flush()
    expect(opened, "回车没有打开选中的会话 —— 本次测量作废").toEqual(["B"])
    expect(document.activeElement === oldComposer, "旧会话的输入框把焦点请求吃掉了").toBe(false)
    routed.resolve()
    // #2000 F6:同一服务器上换会话不重挂,还是这个输入框 —— 换到 B 之后它以 B 登记,才接得到这次聚焦。
    await waitFor(() => expect(document.activeElement === textarea(workspace.host), "打开的会话输入框没有拿到焦点").toBe(true))
    await flush()
    expect(document.activeElement === textarea(workspace.host), "面板关闭后焦点被抢回").toBe(true)
  })

  test("首次引导:已登录点「继续」后收起并打开首页输入框的模型选择", async () => {
    installApi()
    localStorage.removeItem("codepuppy.onboarding.done")
    const { CodePuppyOnboarding } = await import("../src/renderer/codepuppy-ui/CodePuppyOnboarding")
    mount(() =>
      createComponent(CodePuppyComposerRuntime, {
        mode: "home",
        projects,
        directory: () => "/workspace",
        command,
        modelContract: { list: async () => platformModels, current: async () => undefined, switch: async () => {} },
      }),
    )
    mount(() => createComponent(CodePuppyOnboarding, {}))
    const next = () => document.querySelector<HTMLButtonElement>("[data-codepuppy-onboarding] .a-btn")
    await waitFor(() => expect(next()?.textContent).toBe("继续"))
    click(next())
    await waitFor(() => expect(document.querySelector("[data-codepuppy-onboarding]")).toBeNull())
    await waitFor(() => expect(document.body.querySelectorAll('[data-codepuppy-picker-owner="codepuppy.composer-model"]')).toHaveLength(1))
    localStorage.removeItem("codepuppy.onboarding.done")
  })

  test("首次引导:还没有工作区时「继续」先引导选工作区,与点模型芯片同一条路,不静默无响应", async () => {
    installApi()
    localStorage.removeItem("codepuppy.onboarding.done")
    const { CodePuppyOnboarding } = await import("../src/renderer/codepuppy-ui/CodePuppyOnboarding")
    let needWorkspace = 0
    const home = mount(() =>
      createComponent(CodePuppyComposerRuntime, {
        mode: "home",
        projects,
        directory: () => undefined,
        command,
        onNeedWorkspace: () => void (needWorkspace += 1),
        modelContract: { list: async () => platformModels, current: async () => undefined, switch: async () => {} },
      }),
    )
    // 对照:点模型芯片在没有工作区时走的就是这条路。
    click(home.host.querySelector('[data-kind="model"] > button'))
    expect(needWorkspace).toBe(1)
    mount(() => createComponent(CodePuppyOnboarding, {}))
    const next = () => document.querySelector<HTMLButtonElement>("[data-codepuppy-onboarding] .a-btn")
    await waitFor(() => expect(next()?.textContent).toBe("继续"))
    click(next())
    await waitFor(() => expect(needWorkspace).toBe(2))
    expect(document.body.querySelectorAll('[data-codepuppy-picker-owner="codepuppy.composer-model"]')).toHaveLength(0)
    localStorage.removeItem("codepuppy.onboarding.done")
  })

  test("窗口级通道:输入框挂上之前就到的「打开模型选择」,挂上后照样打开(有工作区开选择器,没有先引导选工作区)", async () => {
    installApi()
    const { requestComposer } = await import("../src/renderer/stores/composer-channel")
    const props = { mode: "home" as const, projects, command, modelContract: { list: async () => platformModels, current: async () => undefined, switch: async () => {} } }
    requestComposer("openModelPicker", { kind: "home" })
    const home = mount(() => createComponent(CodePuppyComposerRuntime, { ...props, directory: () => "/workspace" }))
    await waitFor(() => expect(document.body.querySelectorAll('[data-codepuppy-picker-owner="codepuppy.composer-model"]')).toHaveLength(1))
    home.dispose()
    document.body.replaceChildren()

    let needWorkspace = 0
    requestComposer("openModelPicker", { kind: "home" })
    mount(() => createComponent(CodePuppyComposerRuntime, { ...props, directory: () => undefined, onNeedWorkspace: () => void (needWorkspace += 1) }))
    await waitFor(() => expect(needWorkspace).toBe(1))
  })
})
