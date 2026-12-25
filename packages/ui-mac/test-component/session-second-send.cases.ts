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
// 上(真 EngineProviders:时间线读外壳的同步 store),共用同一台假引擎;点发送 → 时间线上必须出现自己发的
// 那句话和引擎的回复。连发三条,第 2、3 条一样要出现。
//
// 假引擎(`fakeEngine`,站在原生客户端的 `fetch` 后面)照 2.x 的行为实现:`POST /api/session/:id/prompt`
// 受理后把用户消息与助手回复落进会话消息表,随后推 `session.step.ended` / `session.execution.succeeded`;
// 时间线上的字只能经生产投影器(services/engine-events)重读消息表、再经同步 store 归约才出现。
//
// 变异验证:让会话页 composer 的发送不经 `c.session.promptAsync`(例如直接 return),本文件第一条用例必须转红。
import { transformAsync } from "@babel/core"
import presetTypescript from "@babel/preset-typescript"
import { GlobalRegistrator } from "@happy-dom/global-registrator"
import { afterAll, afterEach, beforeEach, describe, expect, mock, test } from "bun:test"
import presetSolid from "babel-preset-solid"
import type { ModelInfo as ModelV2Info } from "../src/shared/engine-types"
import type { AccountSummary, AuthState } from "../src/preload/types"
import type { EffectiveCatalog, ProviderKeyStatus } from "../../ext/host/shared/codepuppy-model-types"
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
// 同步 store(stores/engine-sync)用 solid-js/store:少这一行不报错,而是静默失去反应性。
const solidStore = await import("solid-js/store/dist/store.js")
mock.module("solid-js/store", () => solidStore)
const { createComponent } = solid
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


const SESSION_ID = "ses_652"
const DIRECTORY = "/tmp/workspace"

/* ── 假引擎 ────────────────────────────────────────────────────────────────────
   2.x 路由与事件。消息表是引擎的(`fakeEngine` 的 state.messages),记录只供断言读。 */
type EngineMessage = Record<string, unknown>
const record = {
  /** 引擎收到的发送(`POST …/prompt` 的请求体),按会话。 */
  prompts: [] as Array<{ sessionID: string; body: Record<string, unknown> }>,
  /** 按到达顺序的写请求:档位(`/agent`)与命令(`/command`)。 */
  writes: [] as Array<{ path: string; body: Record<string, unknown> }>,
  createdSessions: [] as string[],
  /** 引擎因会话不在而拒绝的请求数。 */
  refused: 0,
  /** 引擎登记的斜杠命令(`GET /api/command`)。 */
  commands: [] as Array<Record<string, unknown>>,
  /** 首页入口交给 startChat 的 opts(档位随它走到 use-projects 的命令发送,那边单独断言)。 */
  startChatOpts: [] as Array<Record<string, unknown> | undefined>,
  seq: 0,
}
let sessionGone = false
let imageFailure: "response" | "throw" | undefined
let holdImagePrompts = false
/** `#1918`:发送请求的回执丢在路上 —— 引擎已受理(`after-admit`)或根本没收到(`before-admit`)。 */
let transportBreak: "after-admit" | "before-admit" | undefined
const sessionInfo = () => ({
  id: SESSION_ID, projectID: "prj_1", title: "整理架构说明", location: { directory: DIRECTORY },
  time: { created: 1, updated: 1 }, cost: 0, tokens: { input: 0, output: 0, reasoning: 0, cache: { read: 0, write: 0 } },
})
const userMessage = (id: string, text: string, created: number, files?: unknown[]) => ({ id, type: "user", text, ...(files?.length ? { files } : {}), time: { created } })
const assistantMessage = (id: string, text: string | undefined, created: number) => ({
  id, type: "assistant", agent: "build", model: { id: "deepseek-reasoner", providerID: "deepseek" },
  content: text === undefined ? [] : [{ type: "text", text }], time: { created, completed: created + 1 },
})
const messagesOf = (engine: FakeEngine, sessionID = SESSION_ID) => (engine.state.messages[sessionID] ??= []) as EngineMessage[]

/** 引擎受理一条发送:用户消息 + 助手回复落表(与 2.x 存储同形)。 */
function admit(engine: FakeEngine, sessionID: string, text: string, files?: unknown[], id?: string) {
  const n = ++record.seq
  const userID = id ?? `msg_u${n}`
  messagesOf(engine, sessionID).push(userMessage(userID, text, 1000 + n, files), assistantMessage(`msg_a${n}`, `回复第 ${n} 条`, 1000 + n))
  return userID
}
const refuse = () => (record.refused++, Response.json({ _tag: "SessionNotFoundError", message: "Session not found" }, { status: 404 }))
/** 2.x 的 prompt 只带 uri 与名字;落表时引擎补上 mime(图片附件都是 png)。 */
const storedFiles = (files: unknown) =>
  ((files as Array<{ uri: string; name?: string }> | undefined) ?? []).map((file) => ({ mime: "image/png", ...(file.name ? { name: file.name } : {}), source: { type: "uri", uri: file.uri } }))

const routes = (engine: () => FakeEngine) => [
  ["POST", /^\/api\/session$/, () => (record.createdSessions.push(SESSION_ID), Response.json({ data: sessionInfo() }))],
  ["GET", /^\/api\/session\/(ses_[^/]+)$/, () => (sessionGone ? refuse() : Response.json({ data: sessionInfo() }))],
  ["GET", /^\/api\/session\/[^/]+\/diff$/, () => Response.json({ data: [] })],
  ["POST", /^\/api\/session\/[^/]+\/(agent|model|command)$/, (call: { path: string; body: Record<string, unknown> }) => {
    if (sessionGone) return refuse()
    record.writes.push({ path: call.path, body: call.body })
    return new Response(null, { status: 204 })
  }],
  ["POST", /^\/api\/session\/([^/]+)\/prompt$/, (call: { body: Record<string, unknown> }, m: RegExpMatchArray) => {
    const sessionID = m[1]!
    if (sessionGone) return refuse()
    record.prompts.push({ sessionID, body: call.body })
    if (imageFailure === "throw") throw new Error("send failed")
    if (imageFailure === "response") return Response.json({ message: "boom" }, { status: 500 })
    if (holdImagePrompts) return Response.json({ data: { id: `msg_held${record.prompts.length}` } })
    if (transportBreak === "before-admit") throw new TypeError("socket hang up")
    // 2.x 按请求里的 messageID 落库(先到者赢);同 id 重发不重复入队。
    if (typeof call.body.id === "string" && messagesOf(engine()).some((message) => message.id === call.body.id)) return Response.json({ data: { id: call.body.id } })
    const id = admit(engine(), sessionID, String(call.body.text ?? ""), storedFiles(call.body.files), typeof call.body.id === "string" ? call.body.id : undefined)
    // 回合收尾:投影器按存储重取消息、发 message.updated,再合成 idle。
    for (const type of ["session.step.ended", "session.execution.succeeded"]) engine().push({ type, location: { directory: DIRECTORY }, data: { sessionID } })
    if (transportBreak === "after-admit") throw new TypeError("socket hang up")
    return Response.json({ data: { id } })
  }],
  ["GET", /^\/api\/command$/, () => Response.json({ data: record.commands })],
  ["GET", /^\/api\/skill$/, () => Response.json({ data: [] })],
  ["GET", /^\/api\/agent$/, () => Response.json({ data: [] })],
  ["GET", /^\/api\/(provider|model)$/, () => Response.json({ data: [] })],
  ["GET", /^\/api\/model\/default$/, () => Response.json({ data: { providerID: "deepseek", id: "deepseek-reasoner" } })],
] as unknown as EngineRoute[]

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

const command = { options: () => [], trigger: () => {} } as unknown as CodePuppyComposerRuntimeProps["command"]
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
const { failSends: failImageSends, stageSend: stageImageSend } = await import("../src/renderer/codepuppy-ui/pending-sends")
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
const { fakeEngine, fakeEngineServer, EngineProviders, SIDECAR } = await import("./fake-engine.fixture")
const { createEngineClient } = await import("../src/renderer/services/engine-client")
const { toMessages } = await import("../src/renderer/services/engine-shapes")
type FakeEngine = ReturnType<typeof fakeEngine>
type EngineRoute = Parameters<typeof fakeEngine>[0] extends (infer R)[] | undefined ? R : never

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

let engine: FakeEngine = fakeEngine(routes(() => engine))
let client = createEngineClient(SIDECAR, { fetch: engine.fetch })

const projects = {
  engineRequest: () => undefined,
  store: { projects: [], ready: true, error: false },
  reload: async () => {},
  createSession: async () => undefined,
  /** 首页入口:与生产 use-projects.startChat 同样的两步(建会话 + 发送),经同一个原生客户端。
   *  第一条消息走的就是这条 —— #652 里它一直是好的,坏的只有会话页那条。 */
  startChat: async (directory: string, text: string, extraParts: unknown[] | undefined, opts: { messageID: string } & Record<string, unknown>) => {
    record.startChatOpts.push(opts)
    try {
      const created = await client.session.create({ directory })
      const sent = await client.session.promptAsync(created.id, { messageID: opts.messageID, delivery: "queue", parts: [{ type: "text", text }, ...((extraParts as never[]) ?? [])] })
      return sent.admitted ? { sessionID: created.id } : sent.failure
    } catch {
      return { kind: "definite" as const, error: "selection-failed" as const }
    }
  },
  sdk: () => client,
  renameSession: async () => false,
  deleteSession: async () => false,
  copySession: async () => undefined,
  ensureDefaultWorkspace: async () => true,
} satisfies CodePuppyProjectsApi

const disposers: Array<() => void> = []
const flush = () => new Promise((resolve) => setTimeout(resolve, 0))
async function waitFor(assertion: () => void, within = 30_000) {
  let failure: unknown
  const deadline = Date.now() + within
  do {
    try {
      assertion()
      return
    } catch (error) {
      failure = error
      await new Promise((resolve) => setTimeout(resolve, 5))
    }
  } while (Date.now() < deadline)
  throw failure
}

/** 生产外壳给对话叶的提供者(页签 → 布局 → 引擎服务器与同步 store),同一台假引擎。返回同步 store 供分批发布用。 */
function mountInEngine(children: () => unknown) {
  const host = document.createElement("div")
  document.body.append(host)
  const server = fakeEngineServer(engine)
  disposers.push(
    render(
      () =>
        createComponent(EngineProviders, {
          server,
          get children() {
            return children() as never
          },
        }),
      host,
    ),
  )
  return { host, sync: server.sync()! }
}

/** 生产会话页的三块,同一棵树、同一台假引擎:
 *  timeline(呈现面)+ session composer(会话内发送)+ home composer(首页入口)。
 *  两个 composer 都是生产 CodePuppyComposerRuntime,只是 mode 不同 —— 这正是 #652 里
 *  「第一条好、第二条起坏」的那条分界线所在。 */
function mountSessionSurface(running: () => boolean) {
  return mountInEngine(() => [
    createComponent(CodePuppySessionTimeline, {}),
    createComponent(CodePuppyComposerRuntime, {
      mode: "session",
      projects,
      directory: () => DIRECTORY,
      sessionID: () => SESSION_ID,
      command,
      modelContract: readyContract(),
      sessionDock: { running, approvalPending: () => false },
    }),
    createComponent(CodePuppyComposerRuntime, {
      mode: "home",
      projects,
      directory: () => DIRECTORY,
      command,
      modelContract: readyContract(),
    }),
  ]).host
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

/** 把一条引擎消息照生产投影(toMessages)分两拍发布进同步 store:先消息、后 parts(真实到达顺序)。 */
function publish(sync: { apply: (directory: string, event: never) => void }, message: EngineMessage, stage: "message" | "parts") {
  const [projected] = toMessages(SESSION_ID, [message as never])
  if (stage === "message") return sync.apply(DIRECTORY, { type: "message.updated", properties: { info: projected!.info } } as never)
  for (const part of projected!.parts) sync.apply(DIRECTORY, { type: "message.part.updated", properties: { part } } as never)
}

beforeEach(() => {
  holdImagePrompts = false
  transportBreak = undefined
  imageFailure = undefined
  sessionGone = false
  failImageSends()
  localStorage.clear() // #2018 未发送草稿的本机留存不跨用例。
  Object.assign(record, { prompts: [], writes: [], createdSessions: [], refused: 0, commands: [], startChatOpts: [], seq: 0 })
  engine = fakeEngine(routes(() => engine))
  engine.state.sessions = [sessionInfo()]
  engine.state.messages[SESSION_ID] = []
  client = createEngineClient(SIDECAR, { fetch: engine.fetch })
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

// `#1918` / `#1932`(DESIGN-v033-core-reliability §4.7):普通发送一律排队、带提交快照的 messageID;草稿只在引擎确认受理后清除,
// 回执丢失时只读对账、绝不自动重发。变异验证:把会话页 composer 的 `delivery: "queue"` 删掉,或在 `admitted` 之前清草稿,本组转红。
describe("#1918 / #1932 发送准入:排队、幂等 messageID、只读对账", () => {
  test("会话页普通发送排队且带 messageID;引擎已受理而回执丢失 ⇒ 对账确认、草稿清空、只发一次", async () => {
    const host = mountSessionSurface(() => false)
    await waitFor(() => expect(composerModel()?.id).toBe(catalog.platformModels[0]!.id))
    transportBreak = "after-admit"
    await send(host, "session", "回执丢了的一条")
    await waitFor(() => expect(surfaceOf(host, "session").querySelector("textarea")!.value).toBe(""))
    expect(record.prompts).toHaveLength(1)
    expect(record.prompts[0]!.body).toMatchObject({ delivery: "queue", text: "回执丢了的一条" })
    expect(String(record.prompts[0]!.body.id)).toMatch(/^msg_/)
    expect(messagesOf(engine).filter((message) => message.id === record.prompts[0]!.body.id)).toHaveLength(1)
  })

  test("引擎根本没收到 ⇒ 草稿保留;用户再按发送沿用同一 messageID,改了内容才换新 id", async () => {
    const host = mountSessionSurface(() => false)
    await waitFor(() => expect(composerModel()?.id).toBe(catalog.platformModels[0]!.id))
    transportBreak = "before-admit"
    await send(host, "session", "断网时的一条")
    await waitFor(() => expect(record.prompts).toHaveLength(1))
    await flush()
    await flush()
    const textarea = surfaceOf(host, "session").querySelector("textarea")!
    expect(textarea.value).toBe("断网时的一条")
    transportBreak = undefined
    await send(host, "session", "断网时的一条")
    await waitFor(() => expect(textarea.value).toBe(""))
    expect(record.prompts.map((prompt) => prompt.body.id)).toEqual([record.prompts[0]!.body.id, record.prompts[0]!.body.id])
    await send(host, "session", "新的一条")
    await waitFor(() => expect(record.prompts).toHaveLength(3))
    expect(record.prompts[2]!.body.id).not.toBe(record.prompts[0]!.body.id)
  })

  test("首页首发排队并把提交快照的 messageID 交给 startChat", async () => {
    const host = mountSessionSurface(() => false)
    await waitFor(() => expect(composerModel()?.id).toBe(catalog.platformModels[0]!.id))
    await send(host, "home", "首页第一条")
    await waitFor(() => expect(record.prompts).toHaveLength(1))
    expect(String(record.startChatOpts[0]?.messageID)).toMatch(/^msg_/)
    expect(record.prompts[0]!.body).toMatchObject({ id: record.startChatOpts[0]?.messageID, delivery: "queue" })
  })
})

describe("#652 会话内连发三条:每一条都必须渲染出来", () => {
  test("第 1 条走首页、第 2/3 条走会话页 —— 三条都渲染出回复(生产那条分界线本身)", async () => {
    const host = mountSessionSurface(() => false)
    await waitFor(() => expect(composerModel()?.id).toBe(catalog.platformModels[0]!.id))

    // —— 第 1 条:首页入口(#652 里这条一直是好的)——
    await send(host, "home", "第一条消息")
    await waitFor(() => expect(host.textContent).toContain("第一条消息"))
    await waitFor(() => expect(host.textContent).toContain("回复第 1 条"))
    expect(record.createdSessions).toEqual([SESSION_ID])

    // 第 2 条发出去之前,先把「这真是后续消息」钉死:会话已有一轮完整对话在场,
    // 而且接下来这一次**不会**再新建会话 —— 排掉「两次都被判成新会话」这个已知陷阱
    // (#652 的旧用例正是栽在这:params 被重置成 {},两次都判新会话,后续分支覆盖率 0%)。
    expect(messagesOf(engine)).toHaveLength(2)

    // —— 第 2 条:会话页 composer(#652 里这条起静默失效)——
    await send(host, "session", "第二条消息")
    await waitFor(() => expect(host.textContent).toContain("第二条消息"))
    await waitFor(() => expect(host.textContent).toContain("回复第 2 条"))

    // —— 第 3 条:同一条路径再来一次 ——
    await send(host, "session", "第三条消息")
    await waitFor(() => expect(host.textContent).toContain("第三条消息"))
    await waitFor(() => expect(host.textContent).toContain("回复第 3 条"))

    // 三条都落在**同一个既有会话**上(只在第 1 条建了一次会话)。
    expect(record.prompts.map((prompt) => [prompt.sessionID, prompt.body.text])).toEqual([
      [SESSION_ID, "第一条消息"],
      [SESSION_ID, "第二条消息"],
      [SESSION_ID, "第三条消息"],
    ])
    expect(record.createdSessions).toEqual([SESSION_ID])
    // 前一条的回复不会因为后一条而消失(「只显示最后一轮」也是一种静默丢失)。
    expect(host.textContent).toContain("回复第 1 条")
  })

  test("运行中发送:输入照样送达并渲染 —— 占位文案说的「发送后排队」是真的", async () => {
    const host = mountSessionSurface(() => true)
    await waitFor(() => expect(composerModel()?.id).toBe(catalog.platformModels[0]!.id))
    // 运行中发送键呈停止形态,Enter 仍是发送路径。
    await waitFor(() => expect(host.querySelector(".a-comp-stop")).not.toBeNull())

    const textarea = surfaceOf(host, "session").querySelector("textarea")!
    textarea.value = "运行中补一句"
    textarea.dispatchEvent(new InputEvent("input", { bubbles: true, data: "运行中补一句" }))
    await flush()
    textarea.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }))

    await waitFor(() => expect(host.textContent).toContain("运行中补一句"))
    await waitFor(() => expect(host.textContent).toContain("回复第 1 条"))
    expect(record.prompts.map((prompt) => prompt.body.text)).toEqual(["运行中补一句"])
  })

  test("引擎拒绝这条发送时不静默:正文留在输入框,时间线上不凭空多出一轮", async () => {
    const host = mountSessionSurface(() => false)
    await waitFor(() => expect(composerModel()?.id).toBe(catalog.platformModels[0]!.id))
    await send(host, "home", "第一条消息")
    await waitFor(() => expect(host.textContent).toContain("回复第 1 条"))

    // 会话在引擎侧消失(重启/清理):引擎对这个会话的请求回 404 SessionNotFoundError。
    sessionGone = true
    await send(host, "session", "会被拒绝的一条")
    await waitFor(() => expect(record.refused).toBeGreaterThan(0))
    await flush()
    await flush()

    expect(surfaceOf(host, "session").querySelector("textarea")!.value).toBe("会被拒绝的一条")
    expect(record.prompts).toHaveLength(1)
    expect(messagesOf(engine)).toHaveLength(2)
    expect(host.textContent).not.toContain("会被拒绝的一条")
  })
})

/* ── REQ-236 AC3(`#1573`):composer 发出的斜杠命令之前,档位 agent 落到会话 ——
   缺席时引擎以默认助手(build,`*: allow`)运行命令,「只读」「请求审批」被整段绕过(方案 §1.3)。
   判据是**生产 composer 让引擎收到的写请求**:会话内那一处读 `/agent` 与 `/command`;首页那一处
   把档位交给 `startChat`,它的命令发送由 use-projects.cases.ts 驱动真 startChat 断言。
   变异验证:把 codepuppy-composer.tsx 命令请求里的 `agent` 删掉,本用例「请求审批」「只读」两格转红。 */
describe("REQ-236 AC3:斜杠命令带档位 agent(与普通发送同一张档位表)", () => {
  test("会话内 /review:全部批准不换、请求审批 codepuppy-ask、只读 codepuppy-readonly;首页 /review 把档位交给 startChat", async () => {
    record.commands = [{ name: "review", source: "command" }]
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
    const commandsSent = () => record.writes.filter((write) => write.path === `/api/session/${SESSION_ID}/command`)
    try {
    const seen: Record<string, unknown> = {}
    for (const perm of ["allow", "ask", "readonly"] as const) {
      setComposerPerm(perm)
      record.writes = []
      tiers.length = 0
      await send(host, "session", "/review")
      await waitFor(() => expect(tiers).toHaveLength(1))
      expect(tiers[0]).toMatchObject({ tier: perm, session: { generation: 1, sessionID: SESSION_ID } })
      expect(record.writes).toHaveLength(0)
      release!()
      await waitFor(() => expect(commandsSent()).toHaveLength(1))
      expect(commandsSent()[0]!.body).toEqual({ name: "review", text: "", delivery: "queue" })
      const agent = record.writes.findIndex((write) => write.path === `/api/session/${SESSION_ID}/agent`)
      if (agent >= 0) expect(agent).toBeLessThan(record.writes.indexOf(commandsSent()[0]!))
      seen[perm] = agent >= 0 ? record.writes[agent]!.body.agent : "<absent>"

      record.startChatOpts = []
      await send(host, "home", "/review")
      await waitFor(() => expect(record.startChatOpts).toHaveLength(1))
      expect(record.startChatOpts[0]?.["perm"]).toBe(perm)
    }
    // 「全部批准」不换档(改动前的请求逐字不变),另两档先落各自的载体。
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
  // 引擎存下的空回合:回合结束、`finish: "unknown"`、没有正文、输出 0 token。
  engine.state.messages[SESSION_ID] = [
    userMessage("msg_u_empty", "写个函数", 1000),
    { ...assistantMessage("msg_a_empty", undefined, 1001), finish: "unknown", tokens: { input: 12, output: 0, reasoning: 0, cache: { read: 0, write: 0 } } },
  ]
}

function mountWithFocusChannel(options: { composer: boolean }) {
  const channel = createComposerFocusChannel()
  return mountInEngine(() => [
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
              approvalPending: () => false,
              registerFocus: channel.register,
            },
          }),
        ]
      : []),
  ]).host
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
    expect(record.prompts).toEqual([])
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
const imageFile = (name: string) => ({ mime: "image/png", name, source: { type: "uri", uri: `data:image/png;base64,${pendingPNG}` } })
/** 一轮已有历史(用户 + 助手),在挂载前落进引擎消息表。 */
const seedHistory = () => void admit(engine, SESSION_ID, "已有历史")
async function pasteImage(host: HTMLElement) {
  const data = new DataTransfer()
  data.items.add(new File([Uint8Array.from(atob(pendingPNG), (c) => c.charCodeAt(0))], "截图.png", { type: "image/png" }))
  surfaceOf(host, "session").querySelector("textarea")!.dispatchEvent(new ClipboardEvent("paste", { bubbles: true, clipboardData: data }))
  await waitFor(() => expect(surfaceOf(host, "session").querySelector(".a-att-thumb")).not.toBeNull())
}

test("#1642 AC1/AC2 已有会话发送图片先显示,两条真实消息与 parts 分批到达时匹配替换且不空白", async () => {
  holdImagePrompts = true
  seedHistory()
  const { host, sync } = mountInEngine(() => [
    createComponent(CodePuppySessionTimeline, {}),
    createComponent(CodePuppyComposerRuntime, {
      mode: "session", projects, directory: () => DIRECTORY, sessionID: () => SESSION_ID, command,
      modelContract: readyContract(), sessionDock: { running: () => false, approvalPending: () => false },
    }),
  ])
  await waitFor(() => expect(host.textContent).toContain("回复第 1 条"))
  await waitFor(() => expect(composerModel()?.id).toBe(catalog.platformModels[0]!.id))
  for (const text of ["第一张图", "第二张图"]) {
    await pasteImage(host)
    await send(host, "session", text)
    await waitFor(() => expect(host.querySelectorAll(".a-tl-user")).toHaveLength(text === "第一张图" ? 2 : 3))
    await waitFor(() => expect(surfaceOf(host, "session").querySelector("textarea")!.value).toBe(""))
  }
  expect(messagesOf(engine)).toHaveLength(2) // UI-only: no fabricated engine record.
  expect(host.querySelector("[data-codepuppy-timeline-empty]")).toBeNull()
  expect(host.querySelector(".a-comp-stop")).toBeNull()
  // #2018:刚发出的最后一回合从按下那一刻就在跑(活跃工作过程);更早的回合不被点亮。
  expect([...host.querySelectorAll("[data-codepuppy-timeline-row=process]")].map((row) => row.getAttribute("data-active"))).toEqual(["true"])
  for (const [index, prompt] of record.prompts.entries()) {
    // 引擎落成的那条:照 2.x 存储(正文 + 引擎补了 mime 的图片)经生产投影,先消息、后 parts。
    const stored = userMessage(`msg_z${index}`, String(prompt.body.text), 2000 + index, storedFiles(prompt.body.files))
    publish(sync, stored, "message")
    await flush()
    expect(host.querySelectorAll(".a-tl-user")).toHaveLength(3)
    expect(host.querySelectorAll(".a-tl-attachments .a-att-thumb")).toHaveLength(2)
    publish(sync, stored, "parts")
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
  publish(sync, userMessage("msg_old", "已有历史", 1), "message")
  await flush()
  expect(host.textContent).toContain("第三张图")
})

test("#2018 AC-01 已有会话发纯文字:按下发送那一刻(请求还没发出)气泡与新的活跃回合已在屏上;引擎回流同一 id 后不重复", async () => {
  seedHistory()
  const host = mountSessionSurface(() => false)
  await waitFor(() => expect(host.textContent).toContain("回复第 1 条"))
  await waitFor(() => expect(composerModel()?.id).toBe(catalog.platformModels[0]!.id))
  await send(host, "session", "纯文字跟进")
  // 同步断言:click 之后一次 await 都没有 —— 发送请求还没出门。
  expect(record.prompts).toHaveLength(0)
  expect([...host.querySelectorAll(".a-tl-user")].map((row) => row.textContent?.includes("纯文字跟进"))).toEqual([false, true])
  expect([...host.querySelectorAll("[data-codepuppy-timeline-row=process]")].map((row) => row.getAttribute("data-active"))).toEqual(["true"])
  await waitFor(() => expect(host.textContent).toContain("回复第 2 条"))
  expect(record.prompts).toHaveLength(1)
  expect(host.querySelectorAll(".a-tl-user")).toHaveLength(2)
  expect(host.textContent?.split("纯文字跟进")).toHaveLength(2)
  expect(host.querySelector("[data-codepuppy-timeline-row=process][data-active=true]")).toBeNull()
})

test("#2018 AC-01 文字发送请求被拒:临时气泡撤回,草稿留在输入框", async () => {
  imageFailure = "response"
  const host = mountSessionSurface(() => false)
  await waitFor(() => expect(composerModel()?.id).toBe(catalog.platformModels[0]!.id))
  await send(host, "session", "会失败的文字")
  expect(host.querySelectorAll(".a-tl-user")).toHaveLength(1)
  await waitFor(() => expect(record.prompts).toHaveLength(1))
  await waitFor(() => expect(host.querySelectorAll(".a-tl-user")).toHaveLength(0))
  expect(host.querySelector("[data-codepuppy-timeline-row=process]")).toBeNull()
  expect(surfaceOf(host, "session").querySelector("textarea")!.value).toBe("会失败的文字")
})

test("#2018 AC-01 会话在跑时发出的消息进排队区:时间线末尾不另造气泡,正在跑的回合不被熄掉", async () => {
  seedHistory()
  const host = mountSessionSurface(() => true)
  await waitFor(() => expect(host.textContent).toContain("回复第 1 条"))
  await waitFor(() => expect(composerModel()?.id).toBe(catalog.platformModels[0]!.id))
  await waitFor(() => expect(host.querySelector(".a-comp-stop")).not.toBeNull())
  const textarea = surfaceOf(host, "session").querySelector("textarea")!
  textarea.value = "排队的话"
  textarea.dispatchEvent(new InputEvent("input", { bubbles: true, data: "排队的话" }))
  await flush()
  textarea.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }))
  expect(host.querySelectorAll(".a-tl-user")).toHaveLength(1)
  await waitFor(() => expect(record.prompts).toHaveLength(1))
})

test("#2018 I-18 未发送的草稿跨重挂(窗口重载)留存,按下发送即清除", async () => {
  const mountComposer = () =>
    mountInEngine(() =>
      createComponent(CodePuppyComposerRuntime, {
        mode: "session", projects, directory: () => DIRECTORY, sessionID: () => SESSION_ID, serverKey: () => "sidecar", command,
        modelContract: readyContract(), sessionDock: { running: () => false, approvalPending: () => false },
      }),
    ).host
  let host = mountComposer()
  const textarea = surfaceOf(host, "session").querySelector("textarea")!
  textarea.value = "写到一半"
  textarea.dispatchEvent(new InputEvent("input", { bubbles: true, data: "写到一半" }))
  await flush()
  // 重载 = 整棵树没了、再挂一个新实例(内存里的暂存都不在)。
  disposers.splice(0).forEach((dispose) => dispose())
  document.body.replaceChildren()
  host = mountComposer()
  await waitFor(() => expect(surfaceOf(host, "session").querySelector("textarea")!.value).toBe("写到一半"))
  await waitFor(() => expect(composerModel()?.id).toBe(catalog.platformModels[0]!.id))
  holdImagePrompts = true
  await send(host, "session", "写到一半")
  expect(localStorage.getItem("codepuppy.composer.drafts") ?? "").not.toContain("写到一半")
  await waitFor(() => expect(surfaceOf(host, "session").querySelector("textarea")!.value).toBe(""))
  disposers.splice(0).forEach((dispose) => dispose())
  document.body.replaceChildren()
  host = mountComposer()
  await flush()
  expect(surfaceOf(host, "session").querySelector("textarea")!.value).toBe("")
})

// Same projected envelopes; only publication order changes (message.updated before parts).
test("#1642 AC2 图片消息等待时发纯文字,文字不能认领图片且发布后不重复", async () => {
  seedHistory()
  const { host, sync } = mountInEngine(() => createComponent(CodePuppySessionTimeline, {}))
  await waitFor(() => expect(host.textContent).toContain("回复第 1 条"))
  const submitted = [{ type: "text", text: "图片 A" }, { type: "file", mime: "image/png", filename: "A.png", url: `data:image/png;base64,${pendingPNG}` }]
  stageImageSend(SESSION_ID, submitted)
  const textB = userMessage("msg_zB", "纯文字 B", 3000)
  publish(sync, textB, "message")
  await flush()
  expect(host.querySelectorAll(".a-tl-user")).toHaveLength(2)
  publish(sync, textB, "parts")
  await flush()
  expect(host.textContent).toContain("纯文字 B")
  expect(host.querySelectorAll(".a-tl-attachments .a-att-thumb")).toHaveLength(1)
  const imageA = userMessage("msg_zA", "图片 A", 3001, [imageFile("A.png")])
  publish(sync, imageA, "message")
  publish(sync, imageA, "parts")
  await flush()
  expect(host.querySelectorAll(".a-tl-user")).toHaveLength(3)
  expect(host.textContent?.split("图片 A")).toHaveLength(2)
  expect(host.textContent).toContain("纯文字 B")
})

test("#1642 AC2 两图乱序发布,同文不同文件名仍各认领自己的消息", async () => {
  seedHistory()
  const { host, sync } = mountInEngine(() => createComponent(CodePuppySessionTimeline, {}))
  await waitFor(() => expect(host.textContent).toContain("回复第 1 条"))
  const names = ["A.png", "B.png"]
  for (const filename of names)
    stageImageSend(SESSION_ID, [{ type: "text", text: "看看这张图" }, { type: "file", mime: "image/png", filename, url: `data:image/png;base64,${pendingPNG}` }])
  for (const index of [1, 0]) {
    const stored = userMessage(`msg_zzz${index}`, "看看这张图", 4000 + index, [imageFile(names[index]!)])
    publish(sync, stored, "message")
    await flush()
    expect(host.querySelectorAll(".a-tl-user")).toHaveLength(3)
    publish(sync, stored, "parts")
    await flush()
    expect(host.querySelectorAll(".a-tl-user")).toHaveLength(3)
    for (const name of names) expect(host.querySelectorAll(`.a-tl-attachments button[aria-label*="${name}"]`)).toHaveLength(1)
  }
})

test.each(["response", "throw"] as const)("#1642 AC3 图片发送请求 %s 失败时撤销临时气泡并保留草稿", async (failure) => {
  imageFailure = failure
  const host = mountSessionSurface(() => false)
  await waitFor(() => expect(composerModel()?.id).toBe(catalog.platformModels[0]!.id))
  await pasteImage(host)
  await send(host, "session", "失败的图片")
  await waitFor(() => expect(record.prompts).toHaveLength(1))
  await waitFor(() => expect(host.querySelectorAll(".a-tl-user")).toHaveLength(0))
  expect(surfaceOf(host, "session").querySelector("textarea")!.value).toBe("失败的图片")
  expect(surfaceOf(host, "session").querySelector(".a-att-thumb")).not.toBeNull()
})
