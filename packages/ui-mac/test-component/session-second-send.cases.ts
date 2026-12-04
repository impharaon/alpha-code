// alpha-code#652 回归闸 —— 「同一个会话里的第二条消息」端到端真发一次,并断言**渲染出来的回复**。
//
// 为什么需要这一条(它补的是一个真实缺口,不是覆盖率):#652 在打包版活了四天,期间 2526 条
// 测试全绿、还过了对抗审计。事后普查发现,**没有任何测试发过第二条消息**:
//   · 唯一那条「发两次」的用例(app/components/prompt-input/submit.test.ts)每次把 params
//     重置成 {},两次都判成新会话 —— 后续消息分支覆盖率 0%;
//   · E2E 的 mock server 连 prompt endpoint 都没有;
//   · 多轮时间线测试靠直接注入 SSE 帧伪造轮次 —— 只证明能**显示**第 2 轮,没证明能**发起**它;
//   · takeover-adapter-coexistence 断的是 `composer` 源码里有没有 `delivery: "queue"` 这段
//     字面量 —— 源码文本断言,对本 bug 会照常通过。
//
// 所以这道闸的判据只认**可观测结果**:生产 CodePuppyComposer + 生产 CodePuppySessionTimeline 挂在同一棵树
// 上,共用同一个假 sidecar;点发送 → 时间线上必须出现自己发的那句话和引擎的回复。连发三条,
// 第 2、3 条一样要出现。
//
// 假 sidecar 同时挂 v1 与 v2 两条发送端点,各自照**生产实测行为**实现,harness 自身不预设哪条
// 是对的:
//   · v1 `session.promptAsync` —— 用户消息与助手回复落进 v1 消息表(`message`/`part`)。alpha
//     时间线消费的就是这张表(serverSync 的 `message.updated` 投影)。
//   · v2 `v2.session.prompt`   —— HTTP 200 受理,回 `{admittedSeq, delivery}`,写进 v2 自己的
//     `session_message`,随后 step.failed(生产实测:全库受理 8 次、failed 8 次、零成功)。
//     alpha 的 store 里**没有任何 `session.next.*` 的 reducer**,两张表也互不投影 —— 于是 UI
//     一个字都不会变。这正是「输入框清空之后再无任何反应」的机制。
//
// 变异验证:把 codepuppy-composer 的会话发送改回 `c.v2.session.prompt`,本文件第一条用例必须转红。
import { transformAsync } from "@babel/core"
import presetTypescript from "@babel/preset-typescript"
import { GlobalRegistrator } from "@happy-dom/global-registrator"
import { afterAll, afterEach, beforeEach, describe, expect, mock, test } from "bun:test"
import presetSolid from "babel-preset-solid"
import type { ModelInfo as ModelV2Info } from "../src/shared/engine-types"
import type { AccountSummary, AuthState } from "../src/preload/types"
import type { EffectiveCatalog, ProviderKeyStatus } from "../src/shared/codepuppy-model-types"
import type { CodePuppyProjectsApi } from "../src/renderer/sidebar/use-projects"
import type { CodePuppyComposerRuntimeProps } from "../src/renderer/codepuppy-ui/codepuppy-composer"
import type { ModelContract } from "../src/renderer/codepuppy-ui/model-contract"
// `#1374`:共享 `window.api` 桩。它只 import 类型(运行期零依赖),所以静态 import 不会
// 在 `mock.module` 之前把 solid-js 之类的东西拖进来。
import { installPreloadStub } from "./preload-stub"
import { effectiveCatalogFixture } from "./effective-catalog.fixture"

GlobalRegistrator.register()
const solid = await import("solid-js/dist/solid.js")
mock.module("solid-js", () => solid)
const solidWeb = await import("solid-js/web/dist/web.js")
mock.module("solid-js/web", () => solidWeb)
const { createComponent, createSignal } = solid
const { render } = solidWeb

class ObserverStub {
  callback: (entries: { target: Element; isIntersecting: boolean }[], observer: ObserverStub) => void
  constructor(callback: ObserverStub["callback"]) {
    this.callback = callback
  }
  observe(el: Element) {
    this.callback([{ target: el, isIntersecting: true }], this)
  }
  unobserve() {}
  disconnect() {}
}
;(globalThis as { IntersectionObserver?: unknown }).IntersectionObserver = ObserverStub
;(globalThis as { ResizeObserver?: unknown }).ResizeObserver = class {
  observe() {}
  unobserve() {}
  disconnect() {}
}

mock.module("@opencode-ai/session-ui/markdown", () => ({
  Markdown: (props: { text?: string; class?: string }) => {
    const el = document.createElement("div")
    if (props.class) el.className = props.class
    solid.createRenderEffect(() => {
      el.textContent = props.text ?? ""
    })
    return el
  },
}))

const SESSION_ID = "ses_652"
const DIRECTORY = "/tmp/workspace"

/* ── 假 sidecar ────────────────────────────────────────────────────────────────
   一个进程内的引擎替身,两条发送端点都在,行为照生产实测。 */
type StoreMessage = Record<string, unknown>
const engine = {
  /** v1 消息表(alpha 时间线消费的那张)。 */
  message: {} as Record<string, StoreMessage[]>,
  part: {} as Record<string, StoreMessage[]>,
  session_status: {} as Record<string, { type: string }>,
  session_diff: {} as Record<string, unknown[]>,
  todo: {} as Record<string, unknown[]>,
  info: {} as Record<string, unknown>,
  /** v2 durable 表(`session_message`)—— 引擎写得下,alpha 的 store 读不出来。 */
  v2SessionMessages: [] as Array<Record<string, unknown>>,
  /** v2 的事件日志(session.next.*)—— alpha reducer 零 case,没有任何渲染路径。 */
  v2Events: [] as Array<{ type: string; detail?: unknown }>,
  v1Prompts: [] as Array<Record<string, unknown>>,
  v2Prompts: [] as Array<Record<string, unknown>>,
  createdSessions: [] as string[],
  /** REQ-236 AC3:引擎登记的斜杠命令(`command.list`)与收到的 `session.command` 请求体。 */
  commands: [] as Array<Record<string, unknown>>,
  commandRequests: [] as Array<Record<string, unknown>>,
  /** 首页入口交给 startChat 的 opts(档位随它走到 use-projects 的命令发送)。 */
  startChatOpts: [] as Array<Record<string, unknown> | undefined>,
  seq: 0,
}

function resetEngine() {
  engine.message = { [SESSION_ID]: [] }
  engine.part = {}
  engine.session_status = {}
  engine.session_diff = {}
  engine.todo = {}
  engine.info = { [SESSION_ID]: { id: SESSION_ID, title: "整理架构说明", directory: DIRECTORY } }
  engine.v2SessionMessages = []
  engine.v2Events = []
  engine.v1Prompts = []
  engine.v2Prompts = []
  engine.createdSessions = []
  engine.commands = []
  engine.commandRequests = []
  engine.startChatOpts = []
  engine.seq = 0
}
resetEngine()

/** store 变更要让 Solid 重算:用一个版本 signal 当依赖(等价于 serverSync 的响应式 store)。 */
const [storeVersion, bumpStoreVersion] = createSignal(0, { equals: false })

/** v1 引擎受理一条 prompt:落用户消息 + 助手回复(与 message.updated 投影同形)。 */
function v1Admit(sessionID: string, parts: Array<Record<string, unknown>>, agent: string | undefined) {
  const n = ++engine.seq
  const userID = `msg_u${n}`
  const assistantID = `msg_a${n}`
  const text = parts.find((part) => part["type"] === "text")?.["text"]
  const messages = (engine.message[sessionID] ??= [])
  messages.push({
    id: userID,
    sessionID,
    role: "user",
    time: { created: 1000 + n },
    agent: agent ?? "build",
    model: { providerID: "deepseek", modelID: "deepseek-reasoner" },
  })
  engine.part[userID] = [{ id: `prt_u${n}`, sessionID, messageID: userID, type: "text", text }]
  messages.push({
    id: assistantID,
    sessionID,
    role: "assistant",
    time: { created: 1000 + n, completed: 1001 + n },
    parentID: userID,
    modelID: "deepseek-reasoner",
    providerID: "deepseek",
    mode: agent ?? "build",
    agent: agent ?? "build",
    path: { cwd: DIRECTORY, root: DIRECTORY },
    cost: 0,
    tokens: { input: 0, output: 0, reasoning: 0, cache: { read: 0, write: 0 } },
  })
  engine.part[assistantID] = [
    { id: `prt_a${n}`, sessionID, messageID: assistantID, type: "text", text: `回复第 ${n} 条` },
  ]
  bumpStoreVersion((value) => value + 1)
}

/** v2 引擎受理一条 prompt:200 OK + admittedSeq,随后 401 死在 step —— UI 侧零投影。 */
function v2Admit(sessionID: string, delivery: string) {
  const seq = engine.v2SessionMessages.length + 20
  engine.v2SessionMessages.push({ seq, sessionID, type: "user" })
  engine.v2Events.push({ type: "session.next.prompt.admitted.1", detail: { seq } })
  engine.v2Events.push({ type: "session.next.prompted.1" })
  engine.v2Events.push({ type: "session.next.step.started.1" })
  engine.v2Events.push({
    type: "session.next.step.failed.2",
    detail: { error: "Provider request failed with HTTP 401: Authentication Fails (governor)" },
  })
  return { data: { admittedSeq: seq, delivery } }
}

let imageFailure: "response" | "throw" | undefined
let holdImagePrompts = false
const sdkClient = {
  command: { list: async () => ({ data: engine.commands }) },
  session: {
    create: async () => {
      engine.createdSessions.push(SESSION_ID)
      return { data: { id: SESSION_ID } }
    },
    promptAsync: async (args: Record<string, unknown>) => {
      engine.v1Prompts.push(args)
      const sessionID = String(args["sessionID"])
      if (engine.info[sessionID] === undefined) return { error: { status: 404 } }
      if (imageFailure === "throw") throw new Error("send failed")
      if (imageFailure === "response") return { error: { status: 500 } }
      if (holdImagePrompts) return {}
      v1Admit(sessionID, (args["parts"] as Array<Record<string, unknown>>) ?? [], args["agent"] as string | undefined)
      return {}
    },
    command: async (args: Record<string, unknown>) => {
      engine.commandRequests.push(args)
      return { data: {} }
    },
    abort: async () => ({}),
  },
  v2: {
    session: {
      get: async (args: { sessionID: string }) => ({ data: { data: { id: args.sessionID, agent: undefined } } }),
      prompt: async (args: Record<string, unknown>) => {
        engine.v2Prompts.push(args)
        return v2Admit(String(args["sessionID"]), String(args["delivery"] ?? "steer"))
      },
      switchAgent: async () => ({}),
      switchModel: async () => ({}),
      permission: { list: async () => ({ data: { data: [] } }) },
    },
  },
}

mock.module("@solidjs/router", () => ({ useNavigate: () => () => {} }))
mock.module("../src/renderer/codepuppy-ui/session-workspace/codepuppy-session-workspace", () => ({
  useCodePuppySessionLiveContext: () => ({
    current: () => ({
      identity: { serverKey: "sidecar", directory: DIRECTORY, sessionID: SESSION_ID },
      title: "整理架构说明",
    }),
    accepts: () => true,
  }),
}))
mock.module("@opencode-ai/app", () => ({
  useServerSDK: () => () => ({ client: sdkClient }),
  useServerSync: () => () => ({
    session: {
      sync: () => Promise.resolve(),
      get data() {
        storeVersion()
        return engine
      },
      history: { more: () => false, loading: () => false, loadMore: () => Promise.resolve() },
    },
  }),
}))

const command = { options: [], trigger: () => {} } as unknown as CodePuppyComposerRuntimeProps["command"]
mock.module("../src/renderer/codepuppy-ui/providers", () => ({ useCommand: () => command }))

Bun.plugin({
  name: "session-second-send-component-test",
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

const { CodePuppyComposerRuntime } = await import("../src/renderer/codepuppy-ui/codepuppy-composer")
const { failImageSends, stageImageSend } = await import("../src/renderer/codepuppy-ui/pending-image-sends")
const { CodePuppySessionTimeline } = await import("../src/renderer/codepuppy-ui/session-timeline/session-timeline")
const {
  composerModel,
  resetComposerModelProjection,
  setComposerAgent,
  setComposerModel,
  setComposerPerm,
  DEFAULT_PERM,
} = await import("../src/renderer/codepuppy-ui/composer-state")
const { createComposerFocusChannel } = await import("../src/renderer/codepuppy-ui/session-workspace/session-workspace-core")

/* ── composer 的模型链前置(与既有 composer 组件用例同一套 fixture)────────────── */
// `#1556`:已应用目录(上游 V4 producer 快照 + 随包 BYOK 首启引导)经生产投影装配,见 effective-catalog.fixture.ts。
const catalog = effectiveCatalogFixture()
const modelInfo = (providerID: string, id: string, name = id): ModelV2Info => ({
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
const platformModels = catalog.platformModels.map((model) =>
  modelInfo(catalog.platformProvider.id, model.id, model.name),
)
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
// `#1374`:`window.api` 的**形状**归共享桩(preload 新增能力时只改那一处,且有 typecheck
// 判据点名漏补的键);本文件只交自己的数据夹具。
installPreloadStub({ catalog, account: summary, providerKeys: keys, auth: loggedIn })

const readyContract = (): ModelContract => ({
  list: async () => platformModels,
  current: async () => ({ providerID: catalog.platformProvider.id, id: catalog.platformModels[0]!.id }),
  switch: async () => {},
})

const projects = {
  engineRequest: () => undefined,
  store: { projects: [], ready: true, error: false },
  reload: async () => {},
  createSession: async () => undefined,
  /** 首页入口:与生产 use-projects.startChat 同样的两步(v1 session.create + v1 promptAsync)。
   *  第一条消息走的就是这条 —— #652 里它一直是好的,坏的只有会话页那条。 */
  startChat: async (_directory: string, text: string, extraParts?: unknown[], opts?: Record<string, unknown>) => {
    engine.startChatOpts.push(opts)
    const created = await sdkClient.session.create()
    const id = created.data.id
    const prompted = await sdkClient.session.promptAsync({
      sessionID: id,
      parts: [{ type: "text", text }, ...((extraParts as Array<Record<string, unknown>>) ?? [])],
    })
    if ((prompted as { error?: unknown }).error !== undefined) return undefined
    return id
  },
  sdk: () => sdkClient as never,
  renameSession: async () => false,
  deleteSession: async () => false,
  copySession: async () => undefined,
  ensureDefaultWorkspace: async () => true,
} satisfies CodePuppyProjectsApi

const disposers: Array<() => void> = []
const flush = () => new Promise((resolve) => setTimeout(resolve, 0))
async function waitFor(assertion: () => void) {
  let failure: unknown
  for (let attempt = 0; attempt < 60; attempt++) {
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

/** 生产会话页的三块,同一棵树、同一个假 sidecar:
 *  timeline(呈现面)+ session composer(会话内发送)+ home composer(首页入口)。
 *  两个 composer 都是生产 CodePuppyComposerRuntime,只是 mode 不同 —— 这正是 #652 里
 *  「第一条好、第二条起坏」的那条分界线所在。 */
function mountSessionSurface(running: () => boolean) {
  const host = document.createElement("div")
  document.body.append(host)
  disposers.push(
    render(
      () => [
        createComponent(CodePuppySessionTimeline, {}),
        createComponent(CodePuppyComposerRuntime, {
          mode: "session",
          projects,
          directory: () => DIRECTORY,
          sessionID: () => SESSION_ID,
          command,
          modelContract: readyContract(),
          sessionDock: { running, contextUsage: () => null, approvalPending: () => false },
        }),
        createComponent(CodePuppyComposerRuntime, {
          mode: "home",
          projects,
          directory: () => DIRECTORY,
          command,
          modelContract: readyContract(),
        }),
      ],
      host,
    ),
  )
  return host
}

const surfaceOf = (host: HTMLElement, mode: "home" | "session") =>
  host.querySelector<HTMLElement>(`[data-codepuppy-composer="${mode}"]`)!

async function send(host: HTMLElement, mode: "home" | "session", text: string) {
  const surface = surfaceOf(host, mode)
  const textarea = surface.querySelector("textarea")!
  textarea.value = text
  textarea.dispatchEvent(new InputEvent("input", { bubbles: true, data: text }))
  await waitFor(() => expect(surface.querySelector<HTMLButtonElement>(".a-comp-send")?.disabled).toBe(false))
  surface.querySelector<HTMLButtonElement>(".a-comp-send")!.click()
}

beforeEach(() => {
  holdImagePrompts = false
  imageFailure = undefined
  failImageSends()
  resetEngine()
  bumpStoreVersion((value) => value + 1)
  document.body.replaceChildren()
})
afterEach(() => {
  disposers.splice(0).reverse().forEach((dispose) => dispose())
  document.body.replaceChildren()
  setComposerModel(null)
  setComposerAgent(null)
  setComposerPerm(DEFAULT_PERM)
  resetComposerModelProjection()
})
afterAll(() => GlobalRegistrator.unregister())

describe("#652 会话内连发三条:每一条都必须渲染出来", () => {
  test("第 1 条走首页、第 2/3 条走会话页 —— 三条都渲染出回复(生产那条分界线本身)", async () => {
    const host = mountSessionSurface(() => false)
    await waitFor(() => expect(composerModel()?.id).toBe(catalog.platformModels[0]!.id))

    // —— 第 1 条:首页入口(#652 里这条一直是好的)——
    await send(host, "home", "第一条消息")
    await waitFor(() => expect(host.textContent).toContain("第一条消息"))
    await waitFor(() => expect(host.textContent).toContain("回复第 1 条"))
    expect(engine.createdSessions).toEqual([SESSION_ID])

    // 第 2 条发出去之前,先把「这真是后续消息」钉死:会话已有一轮完整对话在场,
    // 而且接下来这一次**不会**再新建会话 —— 排掉「两次都被判成新会话」这个已知陷阱
    // (#652 的旧用例正是栽在这:params 被重置成 {},两次都判新会话,后续分支覆盖率 0%)。
    expect(engine.message[SESSION_ID]).toHaveLength(2)

    // —— 第 2 条:会话页 composer(#652 里这条起静默失效)——
    await send(host, "session", "第二条消息")
    await waitFor(() => expect(host.textContent).toContain("第二条消息"))
    await waitFor(() => expect(host.textContent).toContain("回复第 2 条"))

    // —— 第 3 条:同一条路径再来一次 ——
    await send(host, "session", "第三条消息")
    await waitFor(() => expect(host.textContent).toContain("第三条消息"))
    await waitFor(() => expect(host.textContent).toContain("回复第 3 条"))

    // 三条都落在**同一个既有会话**上(只在第 1 条建了一次会话),
    // 而且没有一条走进 v2 那条零成功的链路。
    expect(engine.v1Prompts.map((prompt) => prompt["sessionID"])).toEqual([SESSION_ID, SESSION_ID, SESSION_ID])
    expect(engine.createdSessions).toEqual([SESSION_ID])
    expect(engine.v2Prompts).toEqual([])
    expect(engine.v2SessionMessages).toEqual([])
    // 前一条的回复不会因为后一条而消失(「只显示最后一轮」也是一种静默丢失)。
    expect(host.textContent).toContain("回复第 1 条")
  })

  test("运行中发送:输入照样送达并渲染 —— 占位文案说的「发送后排队」是真的", async () => {
    const host = mountSessionSurface(() => true)
    await waitFor(() => expect(composerModel()?.id).toBe(catalog.platformModels[0]!.id))
    // 运行中发送键呈停止形态,Enter 仍是发送路径。
    await waitFor(() => expect(host.querySelector(".a-comp-stop")).not.toBeNull())

    const textarea = host.querySelector("textarea")!
    textarea.value = "运行中补一句"
    textarea.dispatchEvent(new InputEvent("input", { bubbles: true, data: "运行中补一句" }))
    await flush()
    textarea.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }))

    await waitFor(() => expect(host.textContent).toContain("运行中补一句"))
    await waitFor(() => expect(host.textContent).toContain("回复第 1 条"))
    expect(engine.v2Prompts).toEqual([])
  })

  test("引擎拒绝这条发送时不静默:正文留在输入框,时间线上不凭空多出一轮", async () => {
    const host = mountSessionSurface(() => false)
    await waitFor(() => expect(composerModel()?.id).toBe(catalog.platformModels[0]!.id))
    await send(host, "home", "第一条消息")
    await waitFor(() => expect(host.textContent).toContain("回复第 1 条"))

    // 会话在引擎侧消失(重启/清理):v1 promptAsync 回 { error } 信封。
    delete engine.info[SESSION_ID]
    await send(host, "session", "会被拒绝的一条")
    await waitFor(() => expect(engine.v1Prompts).toHaveLength(2))
    await flush()

    expect(host.querySelector("textarea")!.value).toBe("会被拒绝的一条")
    expect(engine.message[SESSION_ID]).toHaveLength(2)
  })
})

/* ── REQ-236 AC3(`#1573`):composer 发出的斜杠命令请求带档位 agent ——
   缺席时引擎以默认助手(build,`*: allow`)运行命令,「只读」「请求审批」被整段绕过(方案 §1.3)。
   判据是**生产 composer 真发出去的请求体**:会话内那一处直接读 `session.command` 的入参;首页那一处
   把档位交给 `startChat`,它的 `session.command` 请求体由 use-projects.cases.ts 驱动真 startChat 断言。
   变异验证:把 codepuppy-composer.tsx 命令请求里的 `agent` 删掉,本用例「请求审批」「只读」两格转红。 */
describe("REQ-236 AC3:斜杠命令带档位 agent(与普通发送同一张档位表)", () => {
  test("会话内 /review:全部批准不带、请求审批 codepuppy-ask、只读 codepuppy-readonly;首页 /review 把档位交给 startChat", async () => {
    engine.commands = [{ name: "review", source: "command" }]
    const host = mountSessionSurface(() => false)
    await waitFor(() => expect(composerModel()?.id).toBe(catalog.platformModels[0]!.id))

    const sandbox = await import("../src/renderer/codepuppy-ui/sandbox-state")
    const tiers: Array<{ tier: string; session: { sessionID: string; generation: number } }> = []
    let release: (() => void) | undefined
    Object.assign(window.api, { networkEgress: { setTier: (input: typeof tiers[number]) => {
      tiers.push(input)
      return new Promise((resolve) => { release = () => resolve({ ok: true, value: { revision: tiers.length } }) })
    } } })
    sandbox.setSandboxStateForTests({ status: "ready", generation: 1, reason: "boot", fence: "applied" })
    try {
    const seen: Record<string, unknown> = {}
    for (const perm of ["allow", "ask", "readonly"] as const) {
      setComposerPerm(perm)
      engine.commandRequests = []
      tiers.length = 0
      await send(host, "session", "/review")
      await waitFor(() => expect(tiers).toHaveLength(1))
      expect(tiers[0]).toMatchObject({ tier: perm, session: { generation: 1, sessionID: SESSION_ID } })
      expect(engine.commandRequests).toHaveLength(0)
      release!()
      await waitFor(() => expect(engine.commandRequests).toHaveLength(1))
      const request = engine.commandRequests[0]!
      expect(request["command"]).toBe("review")
      seen[perm] = "agent" in request ? request["agent"] : "<absent>"

      engine.startChatOpts = []
      await send(host, "home", "/review")
      await waitFor(() => expect(engine.startChatOpts).toHaveLength(1))
      expect(engine.startChatOpts[0]?.["perm"]).toBe(perm)
    }
    // 「全部批准」不带 agent 键(改动前的请求逐字不变),另两档带各自的载体。
    expect(seen).toEqual({ allow: "<absent>", ask: "codepuppy-ask", readonly: "codepuppy-readonly" })
    } finally {
      sandbox.setSandboxStateForTests(undefined)
      Reflect.deleteProperty(window.api, "networkEgress")
    }
  })
})

/* ── `#1318` AC3:空回合行「修改后再试」——生产时间线 + 生产会话 composer,经 workspace 同一个焦点通道。
   变异验证:把 session-timeline.tsx 的 `focusPrompt` getter 删掉(生产装配不供给该 intent),
   第一条用例转红 —— 那正是缺陷原样:按钮永远不渲染。 */
function seedEmptyTurn() {
  engine.message[SESSION_ID] = [
    {
      id: "msg_u_empty",
      sessionID: SESSION_ID,
      role: "user",
      time: { created: 1000 },
      agent: "build",
      model: { providerID: "deepseek", modelID: "deepseek-reasoner" },
    },
    {
      id: "msg_a_empty",
      sessionID: SESSION_ID,
      role: "assistant",
      time: { created: 1001, completed: 1002 },
      parentID: "msg_u_empty",
      modelID: "deepseek-reasoner",
      providerID: "deepseek",
      mode: "build",
      agent: "build",
      finish: "unknown",
      path: { cwd: DIRECTORY, root: DIRECTORY },
      cost: 0,
      tokens: { input: 12, output: 0, reasoning: 0, cache: { read: 0, write: 0 } },
    },
  ]
  engine.part = { msg_u_empty: [{ id: "prt_u_empty", sessionID: SESSION_ID, messageID: "msg_u_empty", type: "text", text: "写个函数" }] }
  bumpStoreVersion((value) => value + 1)
}

function mountWithFocusChannel(options: { composer: boolean }) {
  const channel = createComposerFocusChannel()
  const host = document.createElement("div")
  document.body.append(host)
  disposers.push(
    render(
      () => [
        createComponent(CodePuppySessionTimeline, { onFocusPrompt: channel.focus }),
        ...(options.composer
          ? [
              createComponent(CodePuppyComposerRuntime, {
                mode: "session",
                projects,
                directory: () => DIRECTORY,
                sessionID: () => SESSION_ID,
                command,
                modelContract: readyContract(),
                sessionDock: {
                  running: () => false,
                  contextUsage: () => null,
                  approvalPending: () => false,
                  registerFocus: channel.register,
                },
              }),
            ]
          : []),
      ],
      host,
    ),
  )
  return host
}

const retryButton = (host: HTMLElement) =>
  host.querySelector<HTMLButtonElement>("[data-codepuppy-timeline-row='empty-turn'] button.a-tl-int-continue")

describe("#1318 AC3 空回合行「修改后再试」把焦点放回输入框", () => {
  test("按钮在生产装配下渲染,点击后会话 composer 的 textarea 获得焦点", async () => {
    seedEmptyTurn()
    const host = mountWithFocusChannel({ composer: true })
    await waitFor(() => expect(host.querySelector("[data-codepuppy-timeline-row='empty-turn']")).not.toBeNull())
    const button = retryButton(host)
    expect(button).not.toBeNull()
    const textarea = surfaceOf(host, "session").querySelector("textarea")!
    expect(document.activeElement).not.toBe(textarea)

    button!.click()
    await flush()
    expect(document.activeElement).toBe(textarea)
    // 只交回焦点,不代发任何东西。
    expect(engine.v1Prompts).toEqual([])
    expect(host.querySelector("[data-codepuppy-timeline-row='empty-turn'] .a-tl-int-failed")).toBeNull()
  })

  test("没有 composer 登记时点击是 no-op:不抛、不出失败提示", async () => {
    seedEmptyTurn()
    const host = mountWithFocusChannel({ composer: false })
    await waitFor(() => expect(retryButton(host)).not.toBeNull())
    const before = document.activeElement
    retryButton(host)!.click()
    await flush()
    expect(document.activeElement).toBe(before)
    expect(host.querySelector("[data-codepuppy-timeline-row='empty-turn'] .a-tl-int-failed")).toBeNull()
  })
})

// Image bytes are the valid PNG fixture already used by attachment-cards.cases.ts.
const pendingPNG = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg=="
test("#1642 AC1/AC2 已有会话发送图片先显示,两条真实消息与 parts 分批到达时匹配替换且不空白", async () => {
  holdImagePrompts = true
  v1Admit(SESSION_ID, [{ type: "text", text: "已有历史" }], "build")
  const host = mountSessionSurface(() => false)
  await waitFor(() => expect(composerModel()?.id).toBe(catalog.platformModels[0]!.id))
  for (const text of ["第一张图", "第二张图"]) {
    const data = new DataTransfer()
    data.items.add(
      new File([Uint8Array.from(atob(pendingPNG), (c) => c.charCodeAt(0))], "截图.png", { type: "image/png" }),
    )
    surfaceOf(host, "session")
      .querySelector("textarea")!
      .dispatchEvent(new ClipboardEvent("paste", { bubbles: true, clipboardData: data }))
    await waitFor(() => expect(surfaceOf(host, "session").querySelector(".a-att-thumb")).not.toBeNull())
    await send(host, "session", text)
    await waitFor(() => expect(host.querySelectorAll(".a-tl-user")).toHaveLength(text === "第一张图" ? 2 : 3))
    await waitFor(() => expect(surfaceOf(host, "session").querySelector("textarea")!.value).toBe(""))
  }
  expect(engine.message[SESSION_ID]).toHaveLength(2) // UI-only: no fabricated engine record.
  expect(host.querySelector("[data-codepuppy-timeline-empty]")).toBeNull()
  expect(host.querySelector(".a-comp-stop")).toBeNull()
  expect(host.querySelector("[data-codepuppy-timeline-row=process]")).toBeNull()
  for (const [index, prompt] of engine.v1Prompts.entries()) {
    const id = `msg_z${index}`
    const info = {
      id,
      sessionID: SESSION_ID,
      role: "user",
      time: { created: Date.now() },
      agent: "build",
      model: { providerID: "test", modelID: "test" },
    }
    engine.message[SESSION_ID]!.push(info)
    bumpStoreVersion((v) => v + 1)
    await flush()
    expect(host.querySelectorAll(".a-tl-user")).toHaveLength(3)
    expect(host.querySelectorAll(".a-tl-attachments .a-att-thumb")).toHaveLength(2)
    engine.part[id] = (prompt.parts as StoreMessage[]).map((part, n) => ({
      ...part,
      id: `${id}-${n}`,
      sessionID: SESSION_ID,
      messageID: id,
    }))
    bumpStoreVersion((v) => v + 1)
    await flush()
    expect(host.querySelectorAll(".a-tl-user")).toHaveLength(3)
    expect(host.querySelectorAll(".a-tl-attachments .a-att-thumb")).toHaveLength(2)
    expect(host.textContent?.split("第一张图")).toHaveLength(2)
    expect(host.textContent?.split("第二张图")).toHaveLength(2)
  }
  // Replayed update and older-page insertion must not consume a later pending send.
  stageImageSend(SESSION_ID, [
    { type: "text", text: "第三张图" },
    { type: "file", mime: "image/png", url: `data:image/png;base64,${pendingPNG}` },
  ])
  engine.message[SESSION_ID]!.unshift({ ...engine.message[SESSION_ID]![0], id: "msg_old" })
  bumpStoreVersion((v) => v + 1)
  await flush()
  expect(host.textContent).toContain("第三张图")
})

// Reuse the message/part envelopes above; only publication order changes (message.updated before parts).
test("#1642 AC2 图片消息等待时发纯文字,文字不能认领图片且发布后不重复", async () => {
  v1Admit(SESSION_ID, [{ type: "text", text: "已有历史" }], "build")
  const host = mountSessionSurface(() => false)
  const submitted = [{ type: "text", text: "图片 A" }, { type: "file", mime: "image/png", filename: "A.png", url: `data:image/png;base64,${pendingPNG}` }]
  stageImageSend(SESSION_ID, submitted)
  const info = engine.message[SESSION_ID]![0]!
  engine.message[SESSION_ID]!.push({ ...info, id: "msg_zB" })
  bumpStoreVersion((v) => v + 1)
  await flush()
  expect(host.querySelectorAll(".a-tl-user")).toHaveLength(2)
  engine.part.msg_zB = [{ type: "text", text: "纯文字 B", id: "prt_B", sessionID: SESSION_ID, messageID: "msg_zB" }]
  bumpStoreVersion((v) => v + 1)
  await flush()
  expect(host.textContent).toContain("纯文字 B")
  expect(host.querySelectorAll(".a-tl-attachments .a-att-thumb")).toHaveLength(1)
  engine.message[SESSION_ID]!.push({ ...info, id: "msg_zA" })
  engine.part.msg_zA = submitted.map((part, n) => ({ ...part, id: `prt_A${n}`, sessionID: SESSION_ID, messageID: "msg_zA" }))
  bumpStoreVersion((v) => v + 1)
  await flush()
  expect(host.querySelectorAll(".a-tl-user")).toHaveLength(3)
  expect(host.textContent?.split("图片 A")).toHaveLength(2)
  expect(host.textContent).toContain("纯文字 B")
})

test("#1642 AC2 两图乱序发布,同文不同文件名仍各认领自己的消息", async () => {
  v1Admit(SESSION_ID, [{ type: "text", text: "已有历史" }], "build")
  const host = mountSessionSurface(() => false)
  const submissions = ["A.png", "B.png"].map((filename) => [
    { type: "text", text: "看看这张图" }, { type: "file", mime: "image/png", filename, url: `data:image/png;base64,${pendingPNG}` },
  ])
  for (const parts of submissions) stageImageSend(SESSION_ID, parts)
  for (const index of [1, 0]) {
    const id = `msg_zzz${index}`
    engine.message[SESSION_ID]!.push({ ...engine.message[SESSION_ID]![0], id })
    bumpStoreVersion((v) => v + 1)
    await flush()
    expect(host.querySelectorAll(".a-tl-user")).toHaveLength(3)
    engine.part[id] = submissions[index]!.map((part, n) => ({ ...part, id: `${id}-${n}`, sessionID: SESSION_ID, messageID: id }))
    bumpStoreVersion((v) => v + 1)
    await flush()
    expect(host.querySelectorAll(".a-tl-user")).toHaveLength(3)
    for (const name of ["A.png", "B.png"])
      expect(host.querySelectorAll(`.a-tl-attachments button[aria-label*="${name}"]`)).toHaveLength(1)
  }
})

test.each(["response", "throw"] as const)("#1642 AC3 图片发送请求 %s 失败时撤销临时气泡并保留草稿", async (failure) => {
  imageFailure = failure
  const host = mountSessionSurface(() => false)
  await waitFor(() => expect(composerModel()?.id).toBe(catalog.platformModels[0]!.id))
  const data = new DataTransfer()
  data.items.add(
    new File([Uint8Array.from(atob(pendingPNG), (c) => c.charCodeAt(0))], "截图.png", { type: "image/png" }),
  )
  surfaceOf(host, "session")
    .querySelector("textarea")!
    .dispatchEvent(new ClipboardEvent("paste", { bubbles: true, clipboardData: data }))
  await waitFor(() => expect(surfaceOf(host, "session").querySelector(".a-att-thumb")).not.toBeNull())
  await send(host, "session", "失败的图片")
  await waitFor(() => expect(engine.v1Prompts).toHaveLength(1))
  await flush()
  expect(host.querySelectorAll(".a-tl-user")).toHaveLength(0)
  expect(surfaceOf(host, "session").querySelector("textarea")!.value).toBe("失败的图片")
  expect(surfaceOf(host, "session").querySelector(".a-att-thumb")).not.toBeNull()
})
