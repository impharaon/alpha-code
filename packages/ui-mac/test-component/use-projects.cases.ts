// #594/#577 回归锁(独立进程运行:隔离仓内其他测试预先缓存的 Solid server 条件导出)。
// 锁「不依赖事件必达」的恢复语义(R1 修复轮扩到 8 条),并覆盖 #692 非 Git 侧栏项目:
//   1. 闩死点一:recovering 后 ready 永不到达(#577 producer 事故)且引擎实际可达
//      → 有界自探必须重建 client。
//   2. recovering → ready 正常路径回归保持,自探不抢跑。
//   3. failed 终态不得被当成 ready 盲连(live 事件路):执行面关闭,自探真实通过后才重建。
//   4. 「立即重试」重读现值(replay 路):failed 现值不盲连;新代 ready 现值必须重建 client。
//   5. R1 Major1:自探建立的 provisional 连接,同代权威 ready 必须强制刷新一次。
//   6. R1 Major2:迟到的 getState 回放不得把新状态回退;完全相同的 ready 允许重复广播。
//   7. R1 Blocker2:自探重建后必须发本地恢复通知 —— composer 链(modelChainState/canSend)
//      真实恢复,而不是只有 SDK client 被构造。
//   8. R1 闩死点三收口:真实点击 picker 的「立即重试」按钮 → client 重建 + 列表恢复。
import { afterAll, afterEach, expect, mock, test } from "bun:test"
import { transformAsync } from "@babel/core"
import presetTypescript from "@babel/preset-typescript"
import { GlobalRegistrator } from "@happy-dom/global-registrator"
import presetSolid from "babel-preset-solid"
import type { ModelInfo as ModelV2Info } from "../src/shared/engine-types"
import type { JSX } from "solid-js"
import type { SidecarGenerationState, AccountSummary, AuthState } from "../src/preload/types"
import type { EffectiveCatalog, ProviderKeyStatus } from "../../ext/host/shared/codepuppy-model-types"
import type { CodePuppyProjectsApi, ServerInfo } from "../src/renderer/sidebar/use-projects"
import type { CodePuppyComposerRuntimeProps } from "../src/renderer/codepuppy-ui/codepuppy-composer"
import type { ModelContract } from "../src/renderer/codepuppy-ui/model-contract"
import { dict as zh } from "../src/renderer/i18n/zh"
// `#1374`:共享 `window.api` 桩(只 import 类型,运行期零依赖 ⇒ 静态 import 不会抢在
// 下面的 `mock.module` 之前拖进 solid-js)。
import { installPreloadStub } from "./preload-stub"
import { effectiveCatalogFixture } from "./effective-catalog.fixture"

GlobalRegistrator.register()
const solid = await import("solid-js/dist/solid.js")
mock.module("solid-js", () => solid)
const solidWeb = await import("solid-js/web/dist/web.js")
mock.module("solid-js/web", () => solidWeb)
const solidStore = await import("solid-js/store/dist/store.js")
mock.module("solid-js/store", () => solidStore)
const { createComponent, createRoot, createSignal } = solid
const { render } = solidWeb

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

// —— preload 桥 stub:subscribe 捕获 runtime-recovery 的内部回调,getState 提供「现值」 ——
let bridgeCb: ((state: SidecarGenerationState) => void) | undefined
let currentState: SidecarGenerationState = { status: "recovering", generation: 0, reason: "boot" }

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
  catalog.byokProviders.map((provider) => [provider.id, { configured: false, source: "none" }]),
) as ProviderKeyStatus
const loggedIn: AuthState = { status: "logged-in", mode: "platform" }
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

// REQ-126 不变量 5(#656):`codepuppy-workspace-ensure` **不 throw**,失败以 `{ok:false}` 回来;而
// main 对**非默认路径**同样返回 `{ok:false}`(那是合法的 no-op,不是失败)。用例逐条设定默认目录
// 与这个回复(Error 实例 = 桥本身炸了),并记录 ensure 到底被调了几次。
const DEFAULT_WORKSPACE_DIR = "/Users/tester/Alpha"
let ensureReply: unknown = { ok: true }
let ensureCalls = 0
/** 默认目录**查询**这条 IPC 的回复;Error 实例 = 查询桥本身炸了(与供给桥炸了是两回事)。 */
let defaultDirReply: unknown = DEFAULT_WORKSPACE_DIR

// `#1374`:`window.api` 的**形状**归共享桩;本文件只交自己的数据夹具与三个独有的键。
// `sidecarGeneration` 刻意只在这里注入 —— runtime-recovery.ts:29 用
// `Boolean(window.api?.sidecarGeneration)` 判「有没有恢复能力」,把它塞进共享桩会改掉
// 另外三个文件的分支。
// alpha-code#1739:一轮对话结束(session.idle)必须取一次账户现值 —— 用例数这条 IPC 被调了几次。
let accountReads = 0
installPreloadStub(
  { catalog, account: summary, providerKeys: keys, auth: loggedIn },
  {
    accountSummary: async () => {
      accountReads++
      return summary
    },
  },
  {
    workspaceDefaultDir: async () => {
      if (defaultDirReply instanceof Error) throw defaultDirReply
      return defaultDirReply
    },
    workspaceEnsureDefault: async () => {
      ensureCalls++
      if (ensureReply instanceof Error) throw ensureReply
      return ensureReply
    },
    sidecarGeneration: {
      getState: async () => currentState,
      subscribe: (cb: (state: SidecarGenerationState) => void) => {
        bridgeCb = cb
        return () => {}
      },
    },
  },
)

// —— 引擎:真原生客户端经 `fakeEngine` 的 `fetch` 打到内存里的 2.x 路由(每条用例一台新的,事件流随用例丢弃)——
// 健康探测 = `GET /api/info`(按开关回答并计数);会话 / 项目 / 发送 / 命令 / 档位与模型 / 目录就绪 marker 都是 2.x 形状。
let healthReachable = false
let healthProbes = 0
/** `GET /api/location` 被问到的目录 = 引擎为它建了实例(#692:绝不能是 `/`;#2000 F1:列左栏一个都不许)。 */
const locatedDirectories: string[] = []
/** 不带项目 / 目录的全局会话分页请求(`first` 或游标),#692:每次都要两页取完。 */
const globalPages: string[] = []
/** 目录就绪 marker(#882):`GET /api/provider/<marker>` 之前 404、之后 200。 */
let markerReady = false
let onMarkerProbe: () => void = () => {}
const sessionInfo = (id: string, directory: string, projectID: string, title: string, created: number) => ({
  id, projectID, title, location: { directory }, time: { created, updated: created }, cost: 0,
  tokens: { input: 0, output: 0, reasoning: 0, cache: { read: 0, write: 0 } },
})
const SESSIONS = Object.fromEntries(
  [
    sessionInfo("ses-documents", "/Users/tester/Documents", "global", "Greeting", 100),
    sessionInfo("ses-root", "/", "global", "Must stay hidden", 95),
    sessionInfo("ses-other-project", "/repos/elsewhere", "git-elsewhere", "Not global", 90),
    sessionInfo("ses-desktop", "/Users/tester/Desktop", "global", "Loose notes", 80),
    sessionInfo("ses-live", "/Users/tester/Downloads", "global", "Live loose chat", 110),
    ...["ses-1", "ses_1573", "ses_home", "ses_elsewhere", "ses_pending_home", "ses_pending_error"].map((id) => sessionInfo(id, "/repos/alpha-code", "git-alpha", id, 1)),
  ].map((session) => [session.id, session]),
)
/** 引擎的临时工作目录(main 经 engineInternalDirectories 告诉 renderer);它上面的会话不是用户的项目(#2000 F1)。 */
const SCRATCH = "/Users/tester/Library/Application Support/com.tide.codepuppy/engine-scratch-cwd"
/** 第一页恰好 200 条(满页 ⇒ 生产要翻下一页):四条 global 夹具之外用别的项目的会话填满。 */
const firstGlobalPage = [
  SESSIONS["ses-documents"],
  SESSIONS["ses-root"],
  SESSIONS["ses-other-project"],
  sessionInfo("ses-scratch", SCRATCH, "global", "Engine scratch", 120),
  sessionInfo("ses-automation-parse", "/Users/tester/Documents", "global", "⏱ 自动化解析(临时)", 131),
  sessionInfo("ses-automation", "/Users/tester/Documents", "global", "⏱ 自动化 · 每日巡检", 130),
  ...Array.from({ length: 194 }, (_, index) => sessionInfo(`ses-filler-${index}`, `/repos/filler-${index}`, "git-filler", "filler", 50)),
]
/** 按项目 id 列会话的请求(#2000 F1)。 */
const projectPages: string[] = []
const { fakeEngine, fakeEngineServer, EngineProviders, SIDECAR } = await import("./fake-engine.fixture")
type FakeEngine = ReturnType<typeof fakeEngine>
const engineRoutes = (): NonNullable<Parameters<typeof fakeEngine>[0]> => [
  ["GET", /^\/api\/info$/, () => {
    healthProbes++
    return healthReachable ? Response.json({ version: "2.2.6" }) : Response.json({ message: "starting" }, { status: 503 })
  }],
  ["GET", /^\/api\/project$/, () =>
    Response.json([
      { id: "global", canonical: "/", time: { created: 0, updated: 0 }, sandboxes: [] },
      { id: "git-alpha", canonical: "/repos/alpha-code", vcs: "git", name: "alpha-code", time: { created: 0, updated: 0 }, sandboxes: [] },
    ])],
  ["GET", /^\/api\/location$/, (call) => {
    const directory = call.query.get("location[directory]") ?? ""
    locatedDirectories.push(directory)
    return Response.json({ directory, project: { id: directory === "/repos/alpha-code" ? "git-alpha" : "prj_other", canonical: directory } })
  }],
  ["GET", /^\/api\/session$/, (call) => {
    if (call.query.get("project")) projectPages.push(call.query.get("project")!)
    if (call.query.get("project") || call.query.get("directory")) return Response.json({ data: [], cursor: {} })
    globalPages.push(call.query.get("cursor") ?? "first")
    return call.query.get("cursor")
      ? Response.json({ data: [SESSIONS["ses-desktop"]], cursor: {} })
      : Response.json({ data: firstGlobalPage, cursor: { next: "page-2" } })
  }],
  // 「查询桥炸了」那条用例要的是「真的走到了 session.create」:引擎这边不答。
  ["POST", /^\/api\/session$/, () => new Promise<Response>(() => {})],
  ["GET", /^\/api\/session\/(ses[^/]*)$/, (_, m) =>
    SESSIONS[m[1]!] ? Response.json({ data: SESSIONS[m[1]!] }) : Response.json({ message: "not found" }, { status: 404 })],
  ["POST", /^\/api\/session\/[^/]+\/(agent|model|command)$/, () => new Response(null, { status: 204 })],
  ["POST", /^\/api\/session\/([^/]+)\/prompt$/, (_, m) => Response.json({ data: { id: `msg_${m[1]}`, sessionID: m[1] } })],
  ["GET", /^\/api\/command$/, () => Response.json({ data: [{ name: "review", source: "command" }] })],
  ["GET", /^\/api\/skill$/, () => Response.json({ data: [] })],
  ["GET", /^\/api\/provider\/([^/]+)$/, (_, m) => {
    onMarkerProbe()
    return markerReady ? Response.json({ data: { id: decodeURIComponent(m[1]!) } }) : Response.json({ _tag: "ProviderNotFoundError", message: "Provider not found" }, { status: 404 })
  }],
  ["GET", /^\/api\/model$/, () => Response.json({ data: [info("alpha", "m")] })],
]
let engine: FakeEngine = fakeEngine(engineRoutes())
/** 这条用例里引擎收到的写请求(方法 + 路径 + 请求体),按到达顺序。 */
const engineWrites = () => engine.calls.filter((call) => call.method === "POST" || call.method === "PATCH").map((call) => ({ path: call.path, body: call.body }))
/** 推一帧 2.x 原始事件(`{ type, location?, data }`),生产的投影器把它变成自有事件帧。 */
const pushEvent = (type: string, data: Record<string, unknown>, directory?: string) =>
  engine.push({ type, ...(directory ? { location: { directory } } : {}), data })

// #1642: production timeline binding, driven by the same public store shape as session-second-send.cases.ts.
let pendingSessionID = "ses_pending_1642"
mock.module("@solidjs/router", () => ({ useNavigate: () => () => {} }))
mock.module("../src/renderer/codepuppy-ui/session-workspace/codepuppy-session-workspace", () => ({
  useCodePuppySessionLiveContext: () => ({ current: () => ({ identity: { serverKey: "sidecar", directory: "/repos/alpha-code", sessionID: pendingSessionID } }) }),
}))
class PendingObserver {
  observe() {}
  unobserve() {}
  disconnect() {}
}
Object.assign(globalThis, { IntersectionObserver: PendingObserver, ResizeObserver: PendingObserver })
const { CodePuppySessionTimeline } = await import("../src/renderer/codepuppy-ui/session-timeline/session-timeline")
const { ToastViewport } = await import("../src/renderer/codepuppy-ui/Toast")
const { failSends: failImageSends } = await import("../src/renderer/codepuppy-ui/pending-sends")

const { useCodePuppyProjects } = await import("../src/renderer/sidebar/use-projects")
const { serverInfoFor } = await import("./server-info.fixture")
const { projectSidebarGroups } = await import("../src/renderer/sidebar/project-display")
const { replayRuntimeRecoveryState, subscribeCatalogUpdated, subscribeRuntimeRecovery } = await import(
  "../src/renderer/runtime-recovery"
)
const { CodePuppyComposerRuntime } = await import("../src/renderer/codepuppy-ui/codepuppy-composer")
const { ModelPickPop } = await import("../src/renderer/codepuppy-ui/codepuppy-composer-model")
const { composerModel, setComposerModel, setComposerAgent, resetComposerModelProjection } = await import(
  "../src/renderer/codepuppy-ui/composer-state"
)
// #882:接线用例要驱动**真的**就绪屏障 —— 只订阅 notifyCatalogUpdated 只能证明「最终被唤醒」,
// 证明不了「事件跑赢了兜底档位」。
const { createModelContract } = await import("../src/renderer/codepuppy-ui/model-contract")
const { CODEPUPPY_V2_CATALOG_READY_PROVIDER_ID } = await import("../../ext/host/shared/codepuppy-config")

const serverInfo: ServerInfo = serverInfoFor({ baseUrl: SIDECAR.http.url, fetch: ((input, init) => engine.fetch(input, init)) as typeof fetch }, { internalDirectories: async () => ({ scratch: [SCRATCH], defaultWorkspace: [] }) })
const tick = (ms = 0) => new Promise((resolve) => setTimeout(resolve, ms))
async function waitFor(assertion: () => void, timeoutMs = 30_000) {
  const deadline = Date.now() + timeoutMs
  let failure: unknown
  for (;;) {
    try {
      assertion()
      return
    } catch (error) {
      failure = error
      if (Date.now() > deadline) throw failure
      await tick(10)
    }
  }
}
const activeDisposals: Array<() => void> = []
/** #882 接线用例里那条**真**兜底定时器;用例结束必须清掉,不许把 tick 漏进下一条用例。 */
const fallbackTimers: Array<ReturnType<typeof setTimeout>> = []
function mountHook(probeDelayMs: number): { api: CodePuppyProjectsApi } {
  let api!: CodePuppyProjectsApi
  const dispose = createRoot((d: () => void) => {
    const [server] = createSignal<ServerInfo | undefined>(serverInfo)
    api = useCodePuppyProjects(server, { delayFor: () => probeDelayMs })
    return d
  })
  activeDisposals.push(dispose)
  return { api }
}
function mountView(view: () => JSX.Element) {
  const host = document.createElement("div")
  document.body.append(host)
  const dispose = render(view, host)
  activeDisposals.push(dispose)
  return host
}
/** 生产时间线读外壳的同步 store:挂在真 EngineProviders 里,同一台假引擎。 */
function mountTimeline() {
  const server = fakeEngineServer(engine)
  return mountView(() =>
    createComponent(EngineProviders, {
      server,
      get children() {
        return createComponent(CodePuppySessionTimeline, {})
      },
    }),
  )
}
const buttonByText = (host: HTMLElement, text: string) =>
  [...host.querySelectorAll("button")].find((b) => b.textContent?.trim() === text)

afterEach(() => {
  fallbackTimers.splice(0).forEach((timer) => clearTimeout(timer))
  activeDisposals.splice(0).forEach((dispose) => dispose())
  document.body.replaceChildren()
  engine = fakeEngine(engineRoutes())
  globalPages.splice(0)
  projectPages.splice(0)
  locatedDirectories.splice(0)
  markerReady = false
  onMarkerProbe = () => {}
  setComposerModel(null)
  setComposerAgent(null)
  resetComposerModelProjection()
})
afterAll(() => GlobalRegistrator.unregister())

test("#594 闩死点一:recovering 后 ready 永不到达、引擎实际可达 → 有界自探重建 client", async () => {
  healthReachable = true
  healthProbes = 0
  const { api } = mountHook(5)
  await tick()
  expect(api.sdk()).toBeUndefined()

  // 冷启动毒丸:recovering 到达(等价 preload 回放),ready 永不到达(#577)
  bridgeCb!({ status: "recovering", generation: 1, reason: "boot" })
  await waitFor(() => expect(api.sdk()).toBeDefined())
  expect(healthProbes).toBeGreaterThan(0)
})

test("#594 回归保持:recovering → ready 正常路径重建 client,自探不抢跑", async () => {
  healthReachable = false
  healthProbes = 0
  const { api } = mountHook(60_000)
  await tick()

  bridgeCb!({ status: "recovering", generation: 2, reason: "structural" })
  await tick()
  expect(api.sdk()).toBeUndefined()

  bridgeCb!({ status: "ready", generation: 2, reason: "structural" })
  await tick()
  expect(api.sdk()).toBeDefined()
  expect(healthProbes).toBe(0)
})

test("#577 T-c(live):failed 终态不得当成 ready 盲连 —— 执行面关闭,自探真实通过后才重建", async () => {
  healthReachable = false
  healthProbes = 0
  const { api } = mountHook(5)
  await tick()

  bridgeCb!({ status: "recovering", generation: 3, reason: "boot" })
  // recovering → failed 必须穿过转换过滤器到达 consumer(shouldApplySidecarState 放行)
  bridgeCb!({ status: "failed", generation: 3, reason: "boot" })
  await tick(60)

  // 引擎不可达期间:不盲连(failed ≠ ready),但自探已武装
  expect(api.sdk()).toBeUndefined()
  expect(healthProbes).toBeGreaterThan(0)

  // 引擎迟到恢复 → 自探自证后重建
  healthReachable = true
  await waitFor(() => expect(api.sdk()).toBeDefined())
})

test("#594 闩死点三(replay 机制):failed 现值不盲连;新代 ready 现值必须重建出 client", async () => {
  healthReachable = false
  healthProbes = 0
  const { api } = mountHook(60_000)
  await tick()

  bridgeCb!({ status: "recovering", generation: 4, reason: "boot" })
  await tick()
  expect(api.sdk()).toBeUndefined()

  // T-c(replay):现值为 failed → 「立即重试」不得据此重建
  currentState = { status: "failed", generation: 4, reason: "boot" }
  await replayRuntimeRecoveryState()
  await tick(20)
  expect(api.sdk()).toBeUndefined()

  // 现值为新代 ready(引擎已 respawn 到 gen5,UI 仍闩在旧态)→ 重试必须重建出 client。
  // 注:同代 failed→ready 按 producer exactly-once 契约不可能产生,replay 也拒绝回退/
  // 二次终态(见 Major2 用例),所以这里用新代 ready —— 真实可达序列。
  currentState = { status: "ready", generation: 5, reason: "boot" }
  await replayRuntimeRecoveryState()
  await tick(20)
  expect(api.sdk()).toBeDefined()
})

test("R1 Major1:自探建立的 provisional 连接,同代权威 ready 必须强制刷新一次", async () => {
  healthReachable = true
  healthProbes = 0
  const { api } = mountHook(5)
  await tick()

  bridgeCb!({ status: "recovering", generation: 6, reason: "structural" })
  await waitFor(() => expect(api.sdk()).toBeDefined())
  const provisional = api.sdk()

  // 同代权威 ready:不得因「同 generation 且已有 client」跳过 —— provisional 连接可能
  // 应答自将死的旧进程,必须重拉 + 重订阅。客户端是服务器唯一的那一个(DESIGN-v033-core-reliability §4.3,
  // 不再按连接自建),所以以「项目又重拉了一次」为证。
  const projectReads = () => engine.calls.filter((call) => call.path === "/api/project").length
  const before = projectReads()
  bridgeCb!({ status: "ready", generation: 6, reason: "structural" })
  await waitFor(() => expect(projectReads()).toBeGreaterThan(before))
  expect(api.sdk()).toBe(provisional)
  expect(api.sdk()).toBe(serverInfo.client)
})

test("R1 Major2:迟到的 getState 回放不得回退新状态;完全相同的 ready 允许重复广播", async () => {
  healthReachable = false
  const { api } = mountHook(60_000)
  await tick()

  bridgeCb!({ status: "recovering", generation: 7, reason: "structural" })
  await tick()
  bridgeCb!({ status: "ready", generation: 7, reason: "structural" })
  await tick()
  const authoritative = api.sdk()
  expect(authoritative).toBeDefined()

  const replayed: SidecarGenerationState[] = []
  const unsubscribe = subscribeRuntimeRecovery((state) => replayed.push(state))
  await tick() // 消化订阅时的当前值回放
  replayed.splice(0)

  // 迟到的 getState 读到旧 recovering(用户点重试时响应尚未回来,期间 live ready 已到)
  // → 必须被丢弃:不得拆掉已恢复的 client,不得污染之后订阅者看到的当前值。
  currentState = { status: "recovering", generation: 7, reason: "structural" }
  await replayRuntimeRecoveryState()
  await tick(20)
  expect(replayed).toEqual([])
  expect(api.sdk()).toBe(authoritative)

  // 完全相同的 ready:允许重复广播(把已恢复的事实再递给停跑的消费链),client 不重建。
  currentState = { status: "ready", generation: 7, reason: "structural" }
  await replayRuntimeRecoveryState()
  await tick(20)
  expect(replayed).toEqual([{ status: "ready", generation: 7, reason: "structural" }])
  expect(api.sdk()).toBe(authoritative)
  unsubscribe()
})

test("R1 Blocker2:自探重建后发本地恢复通知 —— composer 模型链与 canSend 真实恢复", async () => {
  healthReachable = true
  healthProbes = 0
  const { api } = mountHook(30)
  const contract: ModelContract = {
    // 镜像 model-contract.ts 的 fail-closed:client 缺失 = 同步失败,不上网络
    list: async () => {
      if (!api.sdk()) throw new Error("model contract list failed: client missing")
      return platformModels
    },
    current: async () => undefined,
    switch: async () => {},
  }
  const host = mountView(() =>
    createComponent(CodePuppyComposerRuntime, {
      mode: "home",
      projects: api,
      directory: () => "/W",
      command,
      modelContract: contract,
    }),
  )
  // 上一用例把现值留在 ready gen7 —— 订阅回放让 hook 立刻权威建连,composer 首链完成
  //(= Codex 失败序列的 t0:运行中、链已 ready、无循环在跑)。
  await waitFor(() => expect(composerModel()).not.toBeNull())
  const textarea = host.querySelector("textarea.a-comp-input") as HTMLTextAreaElement
  const send = () => host.querySelector("button.a-comp-send") as HTMLButtonElement
  textarea.value = "hello"
  textarea.dispatchEvent(new InputEvent("input", { bubbles: true, data: "hello" }))
  await waitFor(() => expect(send().disabled).toBe(false))

  // t1:respawn 发出 recovering;t2:ready 事件丢失(永不到达)
  bridgeCb!({ status: "recovering", generation: 8, reason: "structural" })
  await tick()
  expect(api.sdk()).toBeUndefined()
  expect(send().disabled).toBe(true) // modelChainState 已闩在 recovering,发送关闭

  // t3:自探成功重建 client;t4:本地恢复通知必须唤醒已停跑的模型链 → canSend 恢复。
  // (修复前:client 重建但无通知,modelChainState 永久 recovering,发送永久禁用。)
  await waitFor(() => expect(api.sdk()).toBeDefined())
  await waitFor(() => expect(send().disabled).toBe(false))
  expect(healthProbes).toBeGreaterThan(0)
})

test("R1 闩死点三收口:真实点击「立即重试」→ client 重建 + 模型列表恢复", async () => {
  healthReachable = false
  healthProbes = 0
  const { api } = mountHook(60_000)
  await tick()
  bridgeCb!({ status: "recovering", generation: 9, reason: "boot" })
  await tick()
  expect(api.sdk()).toBeUndefined()
  // generation 现值已是 ready(producer 已发终态,UI 的事件路丢失)
  currentState = { status: "ready", generation: 9, reason: "boot" }

  const contract: ModelContract = {
    list: async () => {
      if (!api.sdk()) throw new Error("model contract list failed: client missing")
      return platformModels
    },
    current: async () => undefined,
    switch: async () => {},
  }
  let retryCurrentCalls = 0
  const host = mountView(() =>
    createComponent(ModelPickPop, {
      contract,
      directory: () => "/W",
      selected: () => null,
      onSelect: async () => {},
      onPicked: () => {},
      onRetryCurrent: () => {
        retryCurrentCalls++
      },
      modelChainReady: () => true,
    }),
  )
  // client 缺失 → 列表进入 recovering 横幅,出现「立即重试」;本地目录行全部锁死不可选
  await waitFor(() => expect(buttonByText(host, zh["codepuppy.model.retryNow"])).toBeDefined())
  const rows = () => [...host.querySelectorAll(".a-mpp-row")] as HTMLButtonElement[]
  expect(rows().length).toBeGreaterThan(0)
  expect(rows().every((row) => row.disabled)).toBe(true)

  // 修复前:按钮只重跑 fetch 层(loadAll),sdk() 依旧 undefined → 原地同步失败,
  // 横幅与锁死常驻。
  buttonByText(host, zh["codepuppy.model.retryNow"])!.click()
  await waitFor(() => expect(api.sdk()).toBeDefined())
  await waitFor(() => expect(rows().some((row) => !row.disabled)).toBe(true))
  expect(retryCurrentCalls).toBeGreaterThan(0)
  expect(buttonByText(host, zh["codepuppy.model.retryNow"])).toBeUndefined()
})

test("REQ-126 不变量5:默认对话目录的供给结果必须如实回报,非默认路径不当成失败", async () => {
  const { api } = mountHook(0)

  // 非默认路径:main 侧本就不代建任意路径(合法 no-op),不能当失败 —— 否则所有普通项目的会话
  // 创建会被一起挡掉。而且**根本不该发起供给**。
  ensureCalls = 0
  expect(await api.ensureDefaultWorkspace("/repos/alpha-code")).toBe(true)
  expect(ensureCalls).toBe(0)

  ensureReply = { ok: true, dir: DEFAULT_WORKSPACE_DIR }
  expect(await api.ensureDefaultWorkspace(DEFAULT_WORKSPACE_DIR)).toBe(true)
  expect(ensureCalls).toBe(1)

  // 默认目录建不出来(同名被文件占用 / mkdir 失败)—— IPC **不抛**,只回 {ok:false}。
  ensureReply = { ok: false }
  expect(await api.ensureDefaultWorkspace(DEFAULT_WORKSPACE_DIR)).toBe(false)

  // 桥本身炸了(preload 缺失/通道断)同样算没供给成功。
  ensureReply = new Error("bridge down")
  expect(await api.ensureDefaultWorkspace(DEFAULT_WORKSPACE_DIR)).toBe(false)

  ensureReply = { ok: true }
})

test("REQ-126 不变量5:默认目录**查询**桥炸了不得连坐 —— 普通项目照常能创建会话", async () => {
  // 收敛轮抓到的真 bug:查询与供给曾共用一个 try,查询 reject 会落到同一个 catch 返回 false,
  // 于是 createSession/startChat 在"分类不了"时把**所有普通项目**的会话创建一起挡掉。
  // 判据不停在 helper 的布尔上:直接跑真实 createSession,看它到底有没有被这道闸挡下。
  healthReachable = true
  const { api } = mountHook(0)
  bridgeCb!({ status: "recovering", generation: 1, reason: "boot" })
  await waitFor(() => expect(api.sdk()).toBeDefined())

  defaultDirReply = new Error("default-dir bridge down")
  ensureCalls = 0

  // ① helper 层:分类不了 → 放行,且**不发起供给**。
  expect(await api.ensureDefaultWorkspace("/repos/alpha-code")).toBe(true)
  expect(ensureCalls).toBe(0)

  // ② 真实调用层:createSession 必须越过这道闸,进到 session.create(harness 里引擎请求悬挂,
  //    所以"仍未 settle"= 它真的在等引擎;被闸挡下则会立刻 resolve 成 undefined)。
  const pending = Symbol("pending")
  const outcome = await Promise.race([api.createSession("/repos/alpha-code"), tick(50).then(() => pending)])
  expect(outcome).toBe(pending)

  defaultDirReply = DEFAULT_WORKSPACE_DIR
})

// REQ-236 AC3(`#1573`):首页斜杠命令经**真** startChat → 真原生客户端 → 引擎先收到档位 agent、再收到命令。
// 缺席时引擎以默认助手运行命令,「只读」「请求审批」被整段绕过(方案 §1.3)。会话内那一处的请求体在
// session-second-send.cases.ts 断言;首页 composer 把档位交给 startChat 也在那里断言。
// 变异验证:把 use-projects.ts 命令请求里的 `agent` 删掉,本用例「请求审批」「只读」两格转红。
test("REQ-236 AC3:首页斜杠命令之前落到会话的档位 —— 全部批准不换 agent、请求审批 codepuppy-ask、只读 codepuppy-readonly", async () => {
  healthReachable = true
  const { api } = mountHook(0)
  bridgeCb!({ status: "recovering", generation: 1, reason: "boot" })
  await waitFor(() => expect(api.sdk()).toBeDefined())

  const sandbox = await import("../src/renderer/codepuppy-ui/sandbox-state")
  const previousApi = Object.getOwnPropertyDescriptor(window, "api")!
  const tierInputs: Array<{ tier: string; session: { sessionID: string; generation: number } }> = []
  Object.assign(window.api, {
    awaitInitialization: async () => ({ url: serverInfo.baseUrl }),
    networkEgress: { setTier: async (input: typeof tierInputs[number]) => {
      expect(engineWrites().filter((write) => write.path.endsWith("/command"))).toHaveLength(0)
      tierInputs.push(input)
      return { ok: true, value: { revision: tierInputs.length } }
    } },
  })
  sandbox.setSandboxStateForTests({ status: "ready", generation: 1, reason: "boot", fence: "applied" })
  try {
  const seen: Record<string, unknown> = {}
  for (const perm of ["allow", "ask", "readonly"] as const) {
    engine.calls.splice(0)
    // existingSessionID:跳过建会话,直接走命令分支(与「重试复用孤儿会话」同一条路径)。
    const started = await api.startChat("/repos/alpha-code", "/review HEAD~1", [], { messageID: `msg_1573_${perm}`, perm, existingSessionID: "ses_1573" })
    expect(started).toEqual({ sessionID: "ses_1573" })
    const id = "ses_1573"
    expect(tierInputs.at(-1)).toMatchObject({ tier: perm, session: { generation: 1, sessionID: id } })
    // 2.x:档位先落到会话(`POST /agent`),再发命令;两条都在同一次 startChat 里、命令在后。
    const writes = engineWrites()
    const commands = writes.filter((write) => write.path === `/api/session/${id}/command`)
    expect(commands).toEqual([{ path: `/api/session/${id}/command`, body: { name: "review", text: "HEAD~1", delivery: "queue" } }])
    const agent = writes.findIndex((write) => write.path === `/api/session/${id}/agent`)
    if (agent >= 0) expect(agent).toBeLessThan(writes.indexOf(commands[0]!))
    seen[perm] = agent >= 0 ? writes[agent]!.body.agent : "<absent>"
  }
  expect(seen).toEqual({ allow: "<absent>", ask: "codepuppy-ask", readonly: "codepuppy-readonly" })
  } finally {
    sandbox.setSandboxStateForTests(undefined)
    Reflect.deleteProperty(window.api, "networkEgress")
    Reflect.deleteProperty(window.api, "awaitInitialization")
    Object.defineProperty(window, "api", previousApi)
  }
})

// #2000 F1 红在 08c18a2c30:Git 项目的会话先 `GET /api/location` 问项目 id(引擎为它起实例与全部连接器),临时工作目录上的
// 会话被列成一个左栏目录。
test("#692 非 Git 会话冷加载与 SSE 新建都进入真实目录项目,且从不实例化或显示根目录;#2000 F1 列左栏不为任何目录起实例、不显示引擎临时目录", async () => {
  const { api } = mountHook(60_000)

  // runtime-recovery 会向新订阅者回放上一条 ready;等待真实 project.list + 两页全局会话索引完成。
  await waitFor(() => {
    const global = api.store.projects.find((project) => project.id === "global")
    expect(global?.loaded).toBe(true)
    expect(global?.sessions.map((session) => session.id).sort()).toEqual(["ses-desktop", "ses-documents"])
  })
  // 流连上(server.connected)会再拉一次:每一次都从第一页翻到第二页,一页都不少。
  expect(globalPages.length).toBeGreaterThanOrEqual(2)
  expect(globalPages.filter((page) => page === "first").length).toBe(globalPages.filter((page) => page === "page-2").length)
  expect(new Set(globalPages)).toEqual(new Set(["first", "page-2"]))
  // #2000 F1:Git 项目按项目 id 读库,不问引擎它的目录 —— 一个目录都没被实例化。
  await waitFor(() => expect(api.store.projects.find((project) => project.id === "git-alpha")?.loaded).toBe(true))
  expect(locatedDirectories).toEqual([])
  expect(new Set(projectPages)).toEqual(new Set(["git-alpha"]))

  // 生产 display transform 按真实目录拆成侧栏项目,内部 "/" 会话不留下「全局」残桶。
  let groups = projectSidebarGroups(api.store.projects)
  expect(groups.map((project) => project.worktree)).toContain("/Users/tester/Documents")
  expect(groups.map((project) => project.worktree)).toContain("/Users/tester/Desktop")
  expect(groups.map((project) => project.worktree)).not.toContain("/")
  expect(groups.map((project) => project.worktree)).not.toContain(SCRATCH)
  expect(groups.find((project) => project.worktree === "/Users/tester/Documents")?.sessions[0]?.title).toBe("Greeting")

  // 新会话不等 reload:2.x 事件流的 session.created 经投影器取回会话,按 projectID 命中内部哨兵,立刻生成真实目录分组。
  await waitFor(() => expect(engine.connections()).toBeGreaterThan(0))
  pushEvent("session.created", { sessionID: "ses-live" }, "/Users/tester/Downloads")
  await waitFor(() => {
    groups = projectSidebarGroups(api.store.projects)
    expect(groups.find((project) => project.worktree === "/Users/tester/Downloads")?.sessions[0]?.id).toBe("ses-live")
  })
})

test("#1925 归档项目后左栏留有「已归档 N 个项目」入口:列出被归档的项目(Git 项目与普通目录都算),可逐个恢复", async () => {
  const { clearHiddenProjects, hiddenProjects } = await import("../src/renderer/sidebar/sidebar-state")
  const { ChatSidebar } = await import("../src/renderer/shell/chat-sidebar")
  clearHiddenProjects()
  try {
    const { api } = mountHook(60_000)
    await waitFor(() => expect(api.store.projects.find((project) => project.id === "global")?.loaded).toBe(true))
    const host = mountView(() => createComponent(ChatSidebar, { projects: api, onOpenSession: () => {}, onNewChat: () => {}, onOpenProject: () => {}, onSearch: () => {} }))
    /** Kobalte 菜单在指针按下时打开、在指针抬起时选中(与真实点击同一顺序)。 */
    const press = (node: Element | null | undefined) => {
      expect(node instanceof HTMLElement).toBe(true)
      node!.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, cancelable: true, button: 0, pointerType: "mouse" }))
      node!.dispatchEvent(new PointerEvent("pointerup", { bubbles: true, cancelable: true, button: 0, pointerType: "mouse" }))
      ;(node as HTMLElement).click()
    }
    const menuItem = (label: string) => [...document.querySelectorAll('[role="menuitem"]')].find((node) => node.textContent?.trim() === label)
    const section = (name: string) => host.querySelector(`section[aria-label="${name}"]`)
    const archivedEntry = () => host.querySelector('[aria-label^="已归档"]')
    // 归档 / 恢复之后侧栏会重拉项目与会话,重拉中的左栏会重建分组;等它落定再点下一个菜单。
    const settle = () => tick(60)
    const archive = async (name: string) => {
      press(host.querySelector(`[aria-label="${name} 的操作"]`))
      await tick(10)
      press(menuItem("归档项目"))
      await waitFor(() => expect(section(name) === null).toBe(true))
      await settle()
    }
    await waitFor(() => expect(section("alpha-code") !== null && section("Documents") !== null).toBe(true))
    expect(archivedEntry() === null).toBe(true)

    await archive("alpha-code")
    await archive("Documents")
    await waitFor(() => expect(archivedEntry()?.getAttribute("aria-label")).toBe("已归档 2 个项目"))

    // 打开入口:看得到每一个被归档的项目,只恢复点的那一个。
    press(archivedEntry())
    await tick(10)
    expect(menuItem("恢复「Documents」") instanceof HTMLElement).toBe(true)
    press(menuItem("恢复「alpha-code」"))
    await waitFor(() => expect(section("alpha-code") !== null).toBe(true))
    await settle()
    expect(section("Documents") === null).toBe(true)
    expect([...hiddenProjects()]).toEqual(["/Users/tester/Documents"])
    await waitFor(() => expect(archivedEntry()?.getAttribute("aria-label")).toBe("已归档 1 个项目"))

    press(archivedEntry())
    await tick(10)
    press(menuItem("恢复「Documents」"))
    await waitFor(() => expect(section("Documents") !== null).toBe(true))
    expect(archivedEntry() === null).toBe(true)
  } finally {
    clearHiddenProjects()
  }
})

test("#1925 先归档子目录 /tmp/p/c、再归档父目录 /tmp/p,恢复子目录后它回到左栏,不随父目录一起藏着", async () => {
  const { clearHiddenProjects, hiddenProjects } = await import("../src/renderer/sidebar/sidebar-state")
  const { ChatSidebar } = await import("../src/renderer/shell/chat-sidebar")
  clearHiddenProjects()
  // 两个普通目录各有一段对话:父目录 /tmp/p 与它下面的 /tmp/p/c,左栏里是两个独立的项目。
  engine = fakeEngine([
    ["GET", /^\/api\/session$/, (call) =>
      call.query.get("project") || call.query.get("directory")
        ? Response.json({ data: [], cursor: {} })
        : Response.json({ data: [sessionInfo("ses-parent", "/tmp/p", "global", "Parent chat", 100), sessionInfo("ses-child", "/tmp/p/c", "global", "Child chat", 90)], cursor: {} })],
    ...engineRoutes(),
  ])
  try {
    const { api } = mountHook(60_000)
    await waitFor(() => expect(api.store.projects.find((project) => project.id === "global")?.loaded).toBe(true))
    const host = mountView(() => createComponent(ChatSidebar, { projects: api, onOpenSession: () => {}, onNewChat: () => {}, onOpenProject: () => {}, onSearch: () => {} }))
    const press = (node: Element | null | undefined) => {
      expect(node instanceof HTMLElement).toBe(true)
      node!.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, cancelable: true, button: 0, pointerType: "mouse" }))
      node!.dispatchEvent(new PointerEvent("pointerup", { bubbles: true, cancelable: true, button: 0, pointerType: "mouse" }))
      ;(node as HTMLElement).click()
    }
    const menuItem = (label: string) => [...document.querySelectorAll('[role="menuitem"]')].find((node) => node.textContent?.trim() === label)
    const section = (name: string) => host.querySelector(`section[aria-label="${name}"]`)
    const archivedEntry = () => host.querySelector('[aria-label^="已归档"]')
    const settle = () => tick(60)
    const archive = async (name: string) => {
      press(host.querySelector(`[aria-label="${name} 的操作"]`))
      await tick(10)
      press(menuItem("归档项目"))
      await waitFor(() => expect(section(name) === null).toBe(true))
      await settle()
    }
    await waitFor(() => expect(section("p") !== null && section("c") !== null).toBe(true))

    await archive("c")
    await archive("p")
    await waitFor(() => expect(archivedEntry()?.getAttribute("aria-label")).toBe("已归档 2 个项目"))

    press(archivedEntry())
    await tick(10)
    press(menuItem("恢复「c」"))
    await settle()
    expect([...hiddenProjects()]).toEqual(["/tmp/p"])
    await waitFor(() => expect(archivedEntry()?.getAttribute("aria-label")).toBe("已归档 1 个项目"))
    // 恢复的子目录回到左栏,带着它自己的对话;父目录仍归档着。
    await waitFor(() => expect(section("c") !== null).toBe(true))
    expect(section("c")?.textContent).toContain("Child chat")
    expect(section("p") === null).toBe(true)
  } finally {
    clearHiddenProjects()
  }
})

test("#882 global 事件流把 catalog.updated 按 directory 派发给就绪屏障(接线层,不是等价链)", async () => {
  // 没有这一条,use-projects 里那个 case 可以被整段删掉而全仓仍然全绿 —— model-contract 的
  // 单测只驱动 notifyCatalogUpdated,证明不了「引擎真发的那条事件走到了这个函数」。
  const { api } = mountHook(60_000)
  await waitFor(() => expect(api.sdk()).toBeDefined())
  await waitFor(() => expect(engine.connections()).toBeGreaterThan(0))

  const woken: string[] = []
  const unsubscribe = subscribeCatalogUpdated("/repos/alpha-code", () => woken.push("/repos/alpha-code"))
  const unsubscribeOther = subscribeCatalogUpdated("/repos/elsewhere", () => woken.push("/repos/elsewhere"))

  // 控制组:同一条流上的**别的**事件类型不得唤醒任何人(否则这个 case 只是「流是通的」)。
  pushEvent("server.heartbeat", {}, "/repos/alpha-code")
  await tick(20)
  expect(woken).toEqual([])

  // 2.x 的目录变化是 agent / command / skill.updated(带 location),投影器把它们合成 catalog.updated。
  pushEvent("skill.updated", {}, "/repos/alpha-code")
  await waitFor(() => expect(woken).toEqual(["/repos/alpha-code"]))

  // 按 directory 分派:另一个目录的提交只唤醒那个目录的等待者。
  pushEvent("command.updated", {}, "/repos/elsewhere")
  await waitFor(() => expect(woken).toEqual(["/repos/alpha-code", "/repos/elsewhere"]))

  unsubscribe()
  unsubscribeOther()

  // ── 事件到请求的**间隔**,不是「最终收到」 ────────────────────────────────────────
  // R1 Major:上面几条只断言「3 秒内最终被唤醒」。把生产通知延迟 300ms,它们照样全绿 ——
  // 而真实环境里 250ms 的兜底档位已经先发出请求了,事件通路实际上是死的。票面判据是间隔。
  //
  // 所以这里挂**真的**就绪屏障(生产 createModelContract),兜底走**真定时器**(默认 250ms
  // 档位),并在每次探针发生的**那一刻**同步记下已经烧掉了几个兜底 tick。事件路径活着 ⇒
  // 第二次探针看到的 tick 数是 0;事件比兜底慢(或整条链被删)⇒ 兜底先赢,读到 ≥1,当场红。
  let fallbackTicks = 0
  const ticksAtProbe: number[] = []
  onMarkerProbe = () => ticksAtProbe.push(fallbackTicks)
  const { createEngineClient } = await import("../src/renderer/services/engine-client")
  const client = createEngineClient(SIDECAR, { fetch: engine.fetch })
  const contract = createModelContract(() => client, {
    wait: (delayMs: number) =>
      new Promise<void>((resolve) => {
        const timer = setTimeout(() => {
          fallbackTicks++
          resolve()
        }, delayMs)
        fallbackTimers.push(timer)
      }),
  })

  const listing = contract.list("/repos/alpha-code")
  await waitFor(() => expect(ticksAtProbe.length).toBe(1))
  expect(ticksAtProbe).toEqual([0])

  markerReady = true
  pushEvent("agent.updated", {}, "/repos/alpha-code")
  await waitFor(() => expect(ticksAtProbe.length).toBe(2))
  // 判据:第二次探针是**事件**推动的 —— 它发生时一个兜底 tick 都还没烧掉。
  expect(ticksAtProbe[1]).toBe(0)
  expect(await listing).toHaveLength(1)
})

test("#1739 ③ global 事件流上一轮对话结束(session.idle)取一次账户现值,别的事件不取", async () => {
  const { api } = mountHook(60_000)
  await waitFor(() => expect(api.sdk()).toBeDefined())
  await waitFor(() => expect(engine.connections()).toBeGreaterThan(0))

  // 控制组:同一条流上的别的事件不取(否则这条只是「流是通的」)。
  const before = accountReads
  pushEvent("server.heartbeat", {}, "/repos/alpha-code")
  await tick(20)
  expect(accountReads).toBe(before)

  // 2.x 回合以 execution.succeeded 收尾,投影器据此合成 session.idle。
  pushEvent("session.execution.succeeded", { sessionID: "ses-1" }, "/repos/alpha-code")
  await waitFor(() => expect(accountReads).toBe(before + 1))
})

test("#1560 首发:显式选择的模型随首条消息与斜杠命令落到会话(含档位),未显式时两条都不带", async () => {
  const { api } = mountHook(60_000)
  await waitFor(() => expect(api.sdk()).toBeDefined())
  const chosen = { providerID: "deepseek-byok", id: "deepseek-v4-flash", variant: "高" }
  // existingSessionID:只验投递那一段(建会话不在本票范围),不触发 session.create / 侧栏刷新。
  const opts = { existingSessionID: "ses_home", model: chosen }
  engine.calls.splice(0)
  const home = { sessionID: "ses_home" }

  expect(await api.startChat("/repos/alpha-code", "你好", undefined, { ...opts, messageID: "msg_1560_a" })).toEqual(home)
  expect(await api.startChat("/repos/alpha-code", "/review 默认", undefined, { ...opts, messageID: "msg_1560_b" })).toEqual(home)
  expect(await api.startChat("/repos/alpha-code", "你好", undefined, { ...opts, messageID: "msg_1560_c", explicitModel: chosen })).toEqual(home)
  expect(await api.startChat("/repos/alpha-code", "/review 显式", undefined, { ...opts, messageID: "msg_1560_d", explicitModel: chosen })).toEqual(home)

  // 2.x:模型先落到会话(`POST /model`),再投递。未显式时建会话用的默认模型不外溢到投递 —— 一次 `/model` 都没有;
  // 显式时首条消息与斜杠命令之前各落一次,带档位。
  const pinned = { path: "/api/session/ses_home/model", body: { model: { providerID: "deepseek-byok", id: "deepseek-v4-flash", variant: "高" } } }
  // `#1918` / `#1932`:首发带调用方的 messageID、普通发送与命令都排队。
  expect(engineWrites()).toEqual([
    { path: "/api/session/ses_home/prompt", body: { id: "msg_1560_a", text: "你好", delivery: "queue" } },
    { path: "/api/session/ses_home/command", body: { name: "review", text: "默认", delivery: "queue" } },
    pinned,
    { path: "/api/session/ses_home/prompt", body: { id: "msg_1560_c", text: "你好", delivery: "queue" } },
    pinned,
    { path: "/api/session/ses_home/command", body: { name: "review", text: "显式", delivery: "queue" } },
  ])
})

test("#2021 首页正文为空、只附了音视频:startChat 照样把附件投递出去;什么都没有的空草稿不投递", async () => {
  const { api } = mountHook(60_000)
  await waitFor(() => expect(api.sdk()).toBeDefined())
  engine.calls.splice(0)
  const home = { sessionID: "ses_home" }
  expect(await api.startChat("/repos/alpha-code", "", [], { messageID: "msg_2021_blank", existingSessionID: "ses_home" })).toEqual(home)
  expect(engineWrites()).toEqual([])
  // 生产 composer 的媒体附件 part(buildAttachmentParts),元数据形状见 shared/media-attachment.ts。
  const media = { kind: "audio", path: "/outside/录音.mp3", name: "录音.mp3", bytes: 52_000_000, durationMs: null }
  const part = { type: "text", text: "", synthetic: true, metadata: { "codepuppy.media": media } }
  expect(await api.startChat("/repos/alpha-code", "", [part], { messageID: "msg_2021_media", existingSessionID: "ses_home" })).toEqual(home)
  const writes = engineWrites()
  expect(writes).toHaveLength(1)
  expect(writes[0]).toMatchObject({ path: "/api/session/ses_home/prompt", body: { id: "msg_2021_media", text: "", delivery: "queue" } })
  const files = (writes[0]!.body as { files: Array<{ uri: string; name: string }> }).files
  expect(files.map((file) => file.name)).toEqual(["codepuppy-media.json"])
  expect(JSON.parse(Buffer.from(files[0]!.uri.split(",")[1]!, "base64").toString("utf8"))).toEqual(media)
})

// PNG bytes reused from attachment-cards.cases.ts; SSE envelope follows the existing #882 fixture.
// SPEC-desktop-execution-feedback AC-05(DESIGN §4.3):首发的会话 id 在按下发送时铸好,经真 startChat → 真原生客户端
// 透传给 `POST /api/session`。建会话的回执丢了 ⇒ 精确读回同一个 id、同一目录落成才继续,只有一个会话;
// 读不回的歧义报成「暂不确定」而不是「明确未受理」,调用方据此保留同一个 id 再试。
// 变异验证:去掉 createLanded 的精确读回(回执丢失直接报失败)⇒ 第一段转红;歧义也报 selection-failed ⇒ 第二段转红。
test("AC-05 首发建会话:回执丢失时按预铸 id 精确读回、只建一个会话;读不回 ⇒ 暂不确定,不当作明确未受理", async () => {
  const created: Array<{ id?: string; directory?: string }> = []
  const landed: Record<string, ReturnType<typeof sessionInfo>> = {}
  let land = true
  engine = fakeEngine([
    ["POST", /^\/api\/session$/, (call) => {
      const body = call.body as { id?: string; location?: { directory?: string } }
      created.push({ id: body.id, directory: body.location?.directory })
      if (land && body.id && !landed[body.id]) landed[body.id] = sessionInfo(body.id, body.location?.directory ?? "", "git-alpha", "", 1)
      throw new TypeError("socket hang up")
    }],
    ["GET", /^\/api\/session\/(ses[^/]*)$/, (_, m) =>
      landed[m[1]!] ? Response.json({ data: landed[m[1]!] }) : Response.json({ _tag: "SessionNotFoundError", message: "not found" }, { status: 404 })],
    ...engineRoutes(),
  ])
  const { api } = mountHook(60_000)
  await waitFor(() => expect(api.sdk()).toBeDefined())

  const started = await api.startChat("/repos/alpha-code", "首发这一句", [], { messageID: "msg_ac05_lost", sessionID: "ses_ac05_lost" })
  expect(started).toEqual({ sessionID: "ses_ac05_lost" })
  expect(created).toEqual([{ id: "ses_ac05_lost", directory: "/repos/alpha-code" }])
  expect(engineWrites().filter((write) => write.path.endsWith("/prompt")).map((write) => write.path)).toEqual(["/api/session/ses_ac05_lost/prompt"])

  // 建会话的连接断了且读不回这个 id:可能已建也可能没建 ⇒ 暂不确定,不进会话。
  engine.calls.splice(0)
  land = false
  const unknown = await api.startChat("/repos/alpha-code", "第二句", [], { messageID: "msg_ac05_unknown", sessionID: "ses_ac05_unknown_never" })
  expect(unknown).toEqual({ kind: "ambiguous", cause: "transport" })
  expect(engineWrites().filter((write) => write.path.endsWith("/prompt"))).toEqual([])
})

// DESIGN-desktop-execution-feedback §4.3 保留义务:时间线只投影已送达的消息,但侧栏「复制对话内容」照样带上排着的输入;
// 复制途中恰好送达(收件箱读完、或消息页读完那一刻它从收件箱移进消息)既不漏也不重。
// 变异验证:复制不读收件箱 ⇒ 第一段转红;不按 id 去重 ⇒ 第二、四段重复;先读消息页再读收件箱 ⇒ 第三段漏掉那一句。
test("§4.3 侧栏复制对话内容:排着的输入照样复制;复制途中恰好送达不漏不重", async () => {
  const userMessage = (id: string, text: string, created: number) => ({ id, type: "user", text, time: { created } })
  const messages: unknown[] = [
    userMessage("msg_copy_u1", "第一句", 1),
    { id: "msg_copy_a1", type: "assistant", agent: "build", model: { id: "m", providerID: "p" }, content: [{ type: "text", text: "第一答" }], time: { created: 2 } },
  ]
  let inbox: unknown[] = [{ id: "msg_copy_q1", type: "user", payload: { text: "排着的一句" }, delivery: "queue", time: { created: 5 } }]
  let onInboxRead = () => {}
  let onMessageRead = () => {}
  engine = fakeEngine([
    ["GET", /^\/api\/session\/ses_copy\/inbox$/, () => {
      const data = inbox
      onInboxRead()
      return Response.json({ data })
    }],
    ["GET", /^\/api\/session\/ses_copy\/message$/, (call) => {
      const data = call.query.get("order") === "asc" ? [...messages] : [...messages].reverse()
      onMessageRead()
      return Response.json({ data, cursor: {} })
    }],
    ["GET", /^\/api\/session\/ses_copy\/diff$/, () => Response.json({ data: [] })],
    ...engineRoutes(),
  ])
  const { api } = mountHook(60_000)
  await waitFor(() => expect(api.sdk()).toBeDefined())
  const expected = "## 用户\n第一句\n\n## 助手\n第一答\n\n## 用户\n排着的一句"

  expect(await api.copySession("ses_copy")).toBe(expected)

  // 收件箱读到它之后才送达:消息页里已经有它。
  const deliver = () => {
    inbox = []
    messages.push(userMessage("msg_copy_q1", "排着的一句", 5))
  }
  onInboxRead = () => {
    deliver()
    onInboxRead = () => {}
  }
  expect(await api.copySession("ses_copy")).toBe(expected)

  // 消息页读完那一刻送达(先读消息页再读收件箱就两边都错过):照样在。
  messages.pop()
  inbox = [{ id: "msg_copy_q1", type: "user", payload: { text: "排着的一句" }, delivery: "queue", time: { created: 5 } }]
  onMessageRead = () => {
    if (inbox.length) deliver()
    onMessageRead = () => {}
  }
  expect(await api.copySession("ses_copy")).toBe(expected)

  // 已送达却仍在收件箱里读到(两边都有):只复制一次。
  inbox = [{ id: "msg_copy_q1", type: "user", payload: { text: "排着的一句" }, delivery: "queue", time: { created: 5 } }]
  expect(await api.copySession("ses_copy")).toBe(expected)
})

const pendingImage = {
  type: "file",
  mime: "image/png",
  filename: "截图.png",
  url: "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==",
}
test("#1642 AC1 / #2018 AC-01 首页 startChat 返回并跳转前,纯文字与图片都已临时上屏,新回合从按下那一刻开始", async () => {
  pendingSessionID = "ses_pending_home"
  const { api } = mountHook(60_000)
  await waitFor(() => expect(api.sdk()).toBeDefined())
  expect(await api.startChat("/repos/alpha-code", "只发文字", [], { messageID: "msg_1642_text", existingSessionID: pendingSessionID })).toEqual({
    sessionID: pendingSessionID,
  })
  const host = mountTimeline()
  await waitFor(() => expect(host.textContent).toContain("只发文字"))
  expect(host.querySelector("[data-codepuppy-timeline-empty]")).toBeNull()
  const activeProcesses = () =>
    [...host.querySelectorAll("[data-codepuppy-timeline-row=process]")].map((row) => row.getAttribute("data-active"))
  expect(activeProcesses()).toEqual(["true"])
  expect(
    await api.startChat("/repos/alpha-code", "首页图片", [pendingImage], { messageID: "msg_1642_image", existingSessionID: pendingSessionID }),
  ).toEqual({ sessionID: pendingSessionID })
  expect(host.querySelectorAll(".a-tl-user")).toHaveLength(2)
  expect(host.textContent).toContain("首页图片")
  expect(host.querySelector(".a-tl-attachments img")?.getAttribute("src")).toBe(pendingImage.url)
  // 只有最后一回合在跑;更早那条不被点亮。
  expect(activeProcesses()).toEqual(["true"])
  failImageSends(pendingSessionID)
})

test("#1642 AC3 session.error 按会话撤销且只提示一次,sidecar 换代清空其余临时消息", async () => {
  pendingSessionID = "ses_pending_error"
  const { api } = mountHook(60_000)
  await waitFor(() => expect(api.sdk()).toBeDefined())
  await waitFor(() => expect(engine.connections()).toBeGreaterThan(0))
  const host = mountTimeline()
  mountView(() => solid.createComponent(ToastViewport, {}) as HTMLElement)
  document.querySelectorAll<HTMLButtonElement>(".a-toast-x").forEach((button) => button.click())
  await api.startChat("/repos/alpha-code", "会失败的图片", [pendingImage], { messageID: "msg_1642_fail", existingSessionID: pendingSessionID })
  // 2.x 回合失败是 execution.failed,投影器据此合成 session.error。
  const emit = (sessionID: string) => pushEvent("session.execution.failed", { sessionID, error: { message: "hook failed" } }, "/repos/alpha-code")
  emit("ses_elsewhere")
  await tick()
  expect(host.querySelectorAll(".a-tl-user")).toHaveLength(1)
  expect(document.querySelectorAll(".a-toast")).toHaveLength(0)
  emit(pendingSessionID)
  await waitFor(() => expect(host.querySelectorAll(".a-tl-user")).toHaveLength(0))
  expect(document.querySelectorAll(".a-toast")).toHaveLength(1)
  expect(document.querySelector(".a-toast")?.textContent).toContain(zh["codepuppy.composer.sendFailed"])
  // `#1687`(SPEC-error-message-lifetime v1,`867aab286b`):同一句提示按 kind + 文字合并,还开着时再推一次不会多出一条。
  // 所以每次判「有没有再提示」之前先关掉已有的那条 —— 否则重复提示与合并后的一条看起来一样,判据就瞎了。
  const closeToasts = async () => {
    document.querySelectorAll<HTMLButtonElement>(".a-toast-x").forEach((button) => button.click())
    await tick()
    expect(document.querySelectorAll(".a-toast")).toHaveLength(0)
  }
  await closeToasts()
  emit(pendingSessionID)
  await tick()
  expect(document.querySelectorAll(".a-toast")).toHaveLength(0)
  await api.startChat("/repos/alpha-code", "重启前图片", [pendingImage], { messageID: "msg_1642_restart", existingSessionID: pendingSessionID })
  expect(host.querySelectorAll(".a-tl-user")).toHaveLength(1)
  currentState = { status: "recovering", generation: currentState.generation + 1, reason: "boot" }
  bridgeCb!(currentState)
  await tick()
  expect(host.querySelectorAll(".a-tl-user")).toHaveLength(0)
  expect(document.querySelectorAll(".a-toast")).toHaveLength(1)
  expect(document.querySelector(".a-toast")?.textContent).toContain(zh["codepuppy.composer.sendFailed"])
})

