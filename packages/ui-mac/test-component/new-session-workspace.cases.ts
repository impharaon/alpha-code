// REQ-126 CODE-D（#657）——「新对话页工作区选择器 + 切目录不吞内容」的**真组件**闸门。
//
// 独立进程运行:mock.module 会污染同进程其它测试文件(与 codepuppy-composer-model.cases.ts 同因)。
//
// 本文件的判据全部是**可观察结果**:真实挂载 CodePuppyNewSession / CodePuppyHome(内含真实
// CodePuppyComposer),对真实 DOM 点击、真实输入,再断言 DOM 与真实回调收到的值。**不断言源码文本**。
//
// 关键形制:切目录的重挂在这里是**真的** —— harness 复刻上游 `createDraftRoute` 的
// `<Show when={`${server}\0${directory}`} keyed>`(packages/codepuppy-app/src/app.tsx),并在
// `startTransition` 里改 draft(与上游 `tabs.updateDraft` 同路)。每条内容保护用例都先断言
// 「textarea 是新的 DOM 节点」,以证明确实发生了重挂 —— 否则「内容还在」什么也不证明。

import { afterAll, afterEach, beforeEach, describe, expect, mock, test } from "bun:test"
import { transformAsync } from "@babel/core"
import presetTypescript from "@babel/preset-typescript"
import { GlobalRegistrator } from "@happy-dom/global-registrator"
import presetSolid from "babel-preset-solid"
import type { CodePuppyProject, CodePuppyProjectsApi } from "../src/renderer/sidebar/use-projects"
import type { AccountSummary } from "../src/preload/types"
import type { ProviderKeyStatus } from "../../ext/host/shared/codepuppy-model-types"
import type { ComposerAttachment } from "../src/renderer/codepuppy-ui/composer-attachments-core"
import type { MentionPart } from "../src/renderer/codepuppy-ui/composer-autocomplete-core"
import { CODEPUPPY_V2_CATALOG_READY_PROVIDER_ID } from "../../ext/host/shared/codepuppy-config"
// `#1374`:共享 `window.api` 桩(只 import 类型,运行期零依赖)。
import { installPreloadStub } from "./preload-stub"
import { effectiveCatalogFixture } from "./effective-catalog.fixture"

GlobalRegistrator.register()
const solid = await import("solid-js/dist/solid.js")
mock.module("solid-js", () => solid)
const solidWeb = await import("solid-js/web/dist/web.js")
mock.module("solid-js/web", () => solidWeb)
const { createComponent, createSignal, startTransition } = solid
const { render } = solidWeb

Bun.plugin({
  name: "new-session-workspace-component-tests",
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

/* ── seams the leaf borrows from upstream / the router ─────────────────────────
   CodePuppyNewSession reads the draft through upstream `useTabs()` and clears `?prompt=`
   through the router; both are replaced with observable fakes so the assertions can be
   about *what the page asked for*, not about internal calls. */
// #891:「当会话身份用就是错的」的值在本文件里被**故意钉成与 store 的 server 不同**:
// `useServer().key`(当前 active server)恒为 ACTIVE_SERVER_KEY,任一叶回头去读它,判据当场红。
// 首页/新对话页的会话是 `projects.startChat` 在 **store 连着的那个 server** 上建的,身份只能是
// 后者。draft 的 server 段:#925 起 codepuppy-sidebar 建的 draft 已钉在 projects key 上,且
// CodePuppyNewSession 在唯一消费者处把不同值的 draft 收口钉回(#925 审计 Major,上游 Titlebar 的
// 「+ 新标签」/ mod+t 仍按 active server 建 draft)—— 所以本文件默认 draft 带 STORE_SERVER_KEY
// (生产两头收口后的稳态),「上游入口建的 wrong-server draft」由 #925 那组用例显式铺设。
const ACTIVE_SERVER_KEY = "wsl:ubuntu"
/** `projects` 这份 store 真正连着的 server(生产由 `index.tsx` 的 `projectsServerKey` 反查)。 */
const STORE_SERVER_KEY = "sidecar"
/** #894:第三个 server —— 请求在途期间 store 改连到它。三个互不相同,负向夹具才不是退化形状
 *  (两个值时「取另一个」也能蒙对)。 */
const LATER_SERVER_KEY = "wsl:debian"
/** #894 R1 审计:第四个 server —— **第二条用例提交那一刻** store 连的是它,而不是 `STORE_SERVER_KEY`。
 *  两条用例都从 `"sidecar"` 提交时,一个把 href 写死成 `"sidecar"` 的实现两条全绿(生产今天
 *  `projectsServerKey` 恒为 `sidecar`,行为等价 ⇒ 有人真会那么写);提交时的 key 两条不同,
 *  写死单值就同时满足不了 —— 这是本仓「期望值恰好等于一个可硬编码的常量」那一形态的闸。 */
const SUBMIT_TIME_SERVER_KEY = "wsl:fedora"

type DraftRecord = { server: string; directory: string }
const [draft, setDraft] = createSignal<DraftRecord>({ server: STORE_SERVER_KEY, directory: "/ws/a" })
// 上游 tabs.store 的最小形状:哪些 draft 还活着(关掉 = 从这里消失)。
const [liveDrafts, setLiveDrafts] = createSignal<string[]>(["draft-1"])
const updateDraftCalls: Array<{ draftID: string; patch: Partial<DraftRecord> }> = []
const tabs = {
  get store() {
    return liveDrafts().map((draftID) => ({ type: "draft", draftID }))
  },
  draft: () => draft(),
  updateDraft: (draftID: string, patch: Partial<DraftRecord>) => {
    updateDraftCalls.push({ draftID, patch })
    // 与上游 tabs.updateDraft 同路:store 写在 startTransition 内(叶重挂的真实触发方式)。
    void startTransition(() => setDraft((current) => ({ ...current, ...patch })))
  },
}
/** 上游 `useServer()` 的最小形状。故意只给 active server —— 任何叶把它当会话身份用都会被判据抓住。 */
const server = {
  get key() {
    return ACTIVE_SERVER_KEY
  },
}
const [dockMessages, setDockMessages] = solid.createSignal<Array<{ role: "user" | "assistant"; agent: string; id?: string; parentID?: string; time?: { created: number } }> | undefined>([])
// 叶从自有 stores 取页签、服务器与同步 store(#1911);三处都换成上面的可观测替身,其余导出照用生产实现。
const tabsStore = await import("../src/renderer/stores/tabs")
/** #2024:置位时叶拿到的是**生产**页签 store(`createTabsState`),草稿晋升与收口 effect 走真实的响应式顺序。 */
let realTabs: import("../src/renderer/stores/tabs").TabsState | undefined
mock.module("../src/renderer/stores/tabs", () => ({
  ...tabsStore,
  useTabs: () =>
    realTabs ?? {
      all: () => tabs.store,
      draft: () => draft(),
      updateDraft: tabs.updateDraft,
    },
}))
const engineServerStore = await import("../src/renderer/stores/engine-server")
mock.module("../src/renderer/stores/engine-server", () => ({ ...engineServerStore, useServer: () => server }))
// 真 SessionComposerDock 也要在本 harness 挂得起来:它只从同步 store 读本会话的消息(「历史在途」= 还没有消息表),
// 审批 / 提问 / MCP 输入 / 待办一律空,收件箱读不到(client 缺席 ⇒ 排队栏为空)。斜杠登记判据与它们无关。
const engineSyncStore = await import("../src/renderer/stores/engine-sync")
mock.module("../src/renderer/stores/engine-sync", () => ({
  ...engineSyncStore,
  useServerSync: () => ({
    directory: () => ({
      state: {
        ...engineSyncStore.emptyDirectory(),
        status: "ready",
        get message() {
          const messages = dockMessages()
          return messages === undefined ? {} : { "session-9": messages }
        },
      },
    }),
    // 首页右栏的文件页签经同步 store 的客户端列目录 / 找文件;本文件不验它,给空结果。
    client: { api: {}, file: { list: async () => [], find: async () => [], status: async () => [] } },
    on: () => () => {},
    // #1954(DESIGN-v033 §4.1):停靠区绑定会话时登记子树,待答请求按会话树取(先问同步 store 这段会话在哪个目录)。
    // 本 harness 不铺请求 ⇒ 登记即空操作、不定位。
    trackTree: () => () => {},
    session: { directoryOf: () => undefined },
  }),
}))
/** #894:叶真正跳去了哪里。路由本体不参与 —— 记的是叶交给 `useNavigate()` 的那个 href,
 *  再由生产的 `parseRoute` 读回去,编码与解码是两条相反的路,不构成自指等价链。 */
const navigateCalls: string[] = []
// 首页右栏(HomeRightPanel)被新对话页引入:终端的工作区宿主(stores/terminal-channel)换成可观测的 surface,
// 免得把整套终端仿真器拉进来;没铺 surface 时与「不在 TerminalChannelProvider 里」同样缺席。channel 仍由生产的
// mintTerminalEngineChannel 铸,终端引擎适配器(授权等待)跑的是生产代码。
let terminalSurface: Record<string, unknown> | undefined
const terminalChannelStore = await import("../src/renderer/stores/terminal-channel")
const { mintTerminalEngineChannel } = await import("../src/renderer/codepuppy-ui/session-rail/terminal/terminal-engine-adapter-core")
const terminalHandle = () => {
  if (!terminalSurface) throw new Error("useTerminalEngineHandle must be used within TerminalChannelProvider")
  return { surface: terminalSurface, EngineOutput: () => null } as never
}
mock.module("../src/renderer/stores/terminal-channel", () => ({
  ...terminalChannelStore,
  useTerminalEngineHandle: terminalHandle,
  useTerminalEngineChannel: (identity: never, labels: never) => mintTerminalEngineChannel({ engine: terminalHandle(), identity, labels }),
}))

mock.module("@solidjs/router", () => ({
  useSearchParams: () => [{}, () => {}],
  useNavigate: () => (href: string) => {
    navigateCalls.push(href)
    handoffDirectories.push(knownSessionDirectory(href))
  },
}))
/** DESIGN-desktop-execution-feedback §4.3:交接那一刻新会话的目录是否已记给本窗口(会话页一挂上就有目录,工作区不先置空)。 */
const handoffDirectories: Array<string | undefined> = []
const knownSessionDirectory = (href: string) => {
  const sessionID = href.split("/").at(-1) ?? href
  return windowWorkspaceStore.useWindowWorkspace().lastSessionDirectory(decodeURIComponent(sessionID))
}
const windowWorkspaceStore = await import("../src/renderer/stores/window-workspace")
const command = { options: () => [], trigger: () => {} }
mock.module("../src/renderer/codepuppy-ui/providers", () => ({
  useCommand: () => command,
  useContractHealth: () => () => null,
}))

const { CodePuppyNewSession } = await import("../src/renderer/codepuppy-ui/codepuppy-new-session")
const { CodePuppyHome } = await import("../src/renderer/codepuppy-ui/CodePuppyHome")
const { parseRoute } = await import("../src/shared/route-manifest")
const { newSessionDraftStash } = await import("../src/renderer/codepuppy-ui/new-session-draft-stash")
const { resetLaunchesForTests } = await import("../src/renderer/codepuppy-ui/first-send-launch")
const { sessionDraftStash } = await import("../src/renderer/stores/session-drafts")
const { identityKey } = await import("../src/renderer/codepuppy-ui/session-workspace/session-workspace-core")
const { refreshConfigHealth } = await import("../src/renderer/codepuppy-ui/use-config-health")
const { ToastViewport } = await import("../src/renderer/codepuppy-ui/Toast")
const { dict: zh } = await import("../src/renderer/i18n/zh")
// [ac#1225] AI 生成标识的中英两条文案要在**同一个生产节点**上各验一次,所以要能真的切 locale。
// (本包 bunfig 的 preload 把每个 bun test 进程钉在 CODEPUPPY_UI_LOCALE=zh —— 默认渲染的是中文那条。)
const { setLocale } = await import("../src/renderer/i18n")
const {
  resetComposerAgentScopesForTests,
  resetComposerModelProjection,
  resetComposerPermScopesForTests,
  setComposerAgent,
  setComposerModel,
} = await import("../src/renderer/codepuppy-ui/composer-state")
const { extHubOpen, setExtHubOpen } = await import("../src/renderer/extensions/ext-hub-state")
// #891 判据要跑**会话页那一侧的真实 adopt**(不是自己拼一条等价链):seed 写进去的钥匙,
// 只有 SessionComposerMount 按 canonical 身份算出同一把时才认领得到。
const { SessionComposerMount } = await import(
  "../src/renderer/codepuppy-ui/session-workspace/session-composer-mount"
)
const { createComposerDraftStash } = await import(
  "../src/renderer/codepuppy-ui/session-workspace/session-dock-core"
)
// #582(PR#954 审计 Major-2):斜杠 source 的登记判据必须穿过**真 dock**(它才是
// recordSessionSlashOrigin 的生产调用点);registry 的读口用来断言登记结果。
const { SessionComposerDock } = await import(
  "../src/renderer/codepuppy-ui/session-workspace/session-composer-dock"
)
// REQ-159 `#1322`:chip 尾标的两个数据源 —— 沙箱状态(引擎自报,测试直接灌)与写探针(测试给替身,
// 生产是 preload 桥背后被围栏的 sidecar)。
const { setSandboxStateForTests } = await import("../src/renderer/codepuppy-ui/sandbox-state")
const { resetWorkspaceWritableForTests } = await import("../src/renderer/codepuppy-ui/workspace-writable")
const { resetWindowWorkspaceForTests } = await import("../src/renderer/stores/window-workspace")
const { resetSessionSlashOrigins, sessionSlashOriginsFor } = await import(
  "../src/renderer/codepuppy-ui/session-workspace/session-slash-origin"
)

const DEFAULT_WORKSPACE = "/Users/tester/Alpha"

/* ── model chain fixture:composer 不 ready 就不肯提交,而本文件的判据里有两条要走真提交。
      形制照搬 codepuppy-composer-model.cases.ts:真出厂目录 + 已登录平台账户。 ────────────── */
// `#1556`:已应用目录(上游 V4 producer 快照 + 随包 BYOK 首启引导)经生产投影装配,见 effective-catalog.fixture.ts。
const catalog = effectiveCatalogFixture()
const modelInfo = (providerID: string, id: string, name = id) => ({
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
const platformModels = (catalog.platformModels as Array<{ id: string; name: string }>).map((model) =>
  modelInfo((catalog.platformProvider as { id: string }).id, model.id, model.name),
)
const providerKeys: ProviderKeyStatus = Object.fromEntries(
  (catalog.byokProviders as Array<{ id: string }>).map((provider) => [provider.id, { configured: false, source: "none" }]),
)
const accountSummary: AccountSummary = {
  balanceFen: 100_000,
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

const project = (name: string, worktree: string): CodePuppyProject => ({
  id: name,
  worktree,
  name,
  directories: [worktree],
  sessions: [],
  loaded: true,
})

const startChatCalls: Array<{ directory: string; body: string; parts: unknown[] }> = []
const startChatOptions: Array<Parameters<CodePuppyProjectsApi["startChat"]>[3]> = []
/** #888:会话页那一侧**真发**出去的载荷。chip 只证明界面显示对了,这里证明它真的上了线。 */
const promptAsyncCalls: Array<Record<string, unknown>> = []
/** #582:引擎 `/command` 注册表(斜杠发送路径读它;条目的 `source` 是注册方声明,唯一真源)。 */
let commandListEntries: Array<Record<string, unknown>> = []
/** #582:真走了引擎命令通道的调用(斜杠命中注册表时composer 走 session.command,不走 promptAsync)。 */
const sessionCommandCalls: Array<Record<string, unknown>> = []
let abortRecorded = false
/** 只读核实读过哪些 messageID;`landedMessages` = 引擎里确实落成了的那些(回执丢了但消息在)。 */
const landedReads: string[] = []
const landedMessages = new Set<string>()
/** #894:让「会话创建在途」这段窗口真的存在 —— 生产上正是这段时间里用户可以切 server。 */
let startChatGate: { promise: Promise<void>; release: () => void } | undefined
function gateStartChat() {
  let release!: () => void
  const promise = new Promise<void>((next) => (release = () => next()))
  startChatGate = { promise, release }
  return startChatGate
}
function projectsApi(projects: CodePuppyProject[]): CodePuppyProjectsApi {
  return {
    store: { projects, ready: true, error: false },
    reload: async () => {},
    createSession: async () => undefined,
    startChat: async (directory: string, body: string, parts: unknown[] | undefined, opts: Parameters<CodePuppyProjectsApi["startChat"]>[3]) => {
      startChatCalls.push({ directory, body, parts: parts ?? [] })
      startChatOptions.push(opts)
      if (startChatGate) await startChatGate.promise
      return { sessionID: "session-1" }
    },
    // 生产 composer 调 services/engine-client 的 EngineClient:`promptAsync(会话, 载荷)` / `command(会话, 载荷)` /
    // `abort(会话)` / `catalog.commands(目录)`,模型链与 @ 菜单读 `api.*`(去掉信封后的值)。这里把记账的假体摆成那个边界,
    // composer 交出的会话与载荷原封不动记成 `{ sessionID, ...载荷 }`。
    sdk: () =>
      ({
        api: {
          agent: { list: async () => ({ data: [] }) },
          // `GET /api/plugin`: a folder whose plugins are there, which the composer waits for before it reads the helpers.
          plugin: { list: async () => ({ data: [{ id: "codepuppy.ext", state: { status: "active" } }] }) },
          provider: { get: async () => ({ data: { id: CODEPUPPY_V2_CATALOG_READY_PROVIDER_ID } }) },
          model: { list: async () => ({ data: platformModels }) },
          session: { get: async () => ({ id: "s" }), switchModel: async () => {} },
          // I-02:2.x 的资源目录(资源与模板分列;模板的 uriTemplate 是待填模板)。
          mcp: {
            resource: {
              catalog: async () => ({
                data: {
                  resources: [{ server: "docs", name: "guide", uri: "docs://guide" }],
                  templates: [{ server: "docs", name: "record", uriTemplate: "docs://records/{id}" }],
                },
              }),
            },
          },
        },
        catalog: { commands: async () => commandListEntries },
        file: { find: async () => [], status: async () => [] },
        session: {
          // DESIGN-desktop-execution-feedback §4.3:回执没拿到之后的只读核实(按原会话 + 原 messageID 读)。
          get: async (sessionID: string) => ({ id: sessionID, directory: startChatCalls.at(-1)?.directory }),
          landed: async (_sessionID: string, messageID: string) => {
            landedReads.push(messageID)
            return landedMessages.has(messageID)
          },
          abort: async () => {
            const { userStoppedTurn } = await import("../src/renderer/codepuppy-ui/session-workspace/user-stopped-turns")
            abortRecorded = userStoppedTurn("msg_stop_loading")
          },
          // #652 起会话内发送与首页 startChat 同走 promptAsync。
          promptAsync: async (sessionID: string, body: Record<string, unknown>) => {
            promptAsyncCalls.push({ sessionID, ...body })
            return { admitted: true as const }
          },
          // #582:斜杠命中注册表 ⇒ 走引擎命令通道;回这条命令那个回合的助手消息(其 id 是登记的对齐锚)。
          command: async (sessionID: string, body: Record<string, unknown>) => {
            sessionCommandCalls.push({ sessionID, ...body })
            return { info: { id: `msg_slash_${sessionCommandCalls.length}` }, parts: [] }
          },
        },
      }) as never,
    renameSession: async () => false,
    shareSession: async () => undefined,
    deleteSession: async () => false,
    copySession: async () => undefined,
  } as unknown as CodePuppyProjectsApi
}

let pickedDirectory: string | undefined
const pickerCalls: number[] = []
/** 默认对话目录的解析可控:undefined = 立即返回;否则返回一个测试自己 resolve 的 promise。 */
let defaultWorkspaceGate: { promise: Promise<string>; resolve: (dir: string) => void } | undefined
// `#1374`:`window.api` 的**形状**归共享桩;本文件只交自己的数据夹具与三个独有的键
// (目录选择器与默认目录的返回值**就是**本文件的判据本体)。
// 顺带删掉了旧桩里的 `config: { health, subscribe }` —— preload 真面上没有这个键
// (`keyof ElectronAPI` 里没有),全仓也没有任何 `api.config` 的读者:它是一份只对自己
// 成立的假面。
function installApi() {
  installPreloadStub(
    {
      catalog,
      account: accountSummary,
      providerKeys,
      auth: { status: "logged-in", mode: "platform" },
    },
    {},
    {
      openPath: () => {},
      workspaceDefaultDir: () => defaultWorkspaceGate?.promise ?? Promise.resolve(DEFAULT_WORKSPACE),
      openDirectoryPicker: async () => {
        pickerCalls.push(1)
        return pickedDirectory
      },
      contracts: { health: async () => null, subscribe: () => () => {} },
    },
  )
}

const disposers: Array<() => void> = []
function mount(view: () => unknown) {
  const host = document.createElement("div")
  document.body.append(host)
  disposers.push(render(view as () => never, host))
  return host
}
const flush = () => new Promise((resolve) => setTimeout(resolve, 0))
const textarea = (host: HTMLElement) => host.querySelector<HTMLTextAreaElement>("textarea.a-comp-input")
const chipButton = (host: HTMLElement) => host.querySelector<HTMLButtonElement>("button.a-ws-chip")!
const popItems = (host: HTMLElement) => Array.from(host.querySelectorAll<HTMLButtonElement>(".a-pop-item"))
const attachmentNames = (host: HTMLElement) =>
  Array.from(host.querySelectorAll(".a-comp-att .a-comp-att-name")).map((el) => el.textContent)

function type(el: HTMLTextAreaElement, value: string) {
  el.value = value
  el.dispatchEvent(new Event("input", { bubbles: true }))
}

async function openChipAndPick(host: HTMLElement, label: string) {
  chipButton(host).click()
  await flush()
  const item = popItems(host).find((button) => (button.textContent ?? "").includes(label))
  expect(item, `chip 条目「${label}」不存在:${popItems(host).map((b) => b.textContent)}`).toBeDefined()
  item!.click()
  await flush()
  await flush()
}

const attachment = (id: string, name: string): ComposerAttachment => ({
  id,
  name,
  mime: "image/png",
  kind: "image",
  size: 1024,
  url: `data:image/png;base64,${id}`,
})
const mention: MentionPart = { type: "file", path: "src/a.ts", content: "@src/a.ts" }

const toastTitles = () => Array.from(document.querySelectorAll(".a-toast-body b")).map((el) => el.textContent)
function mountToasts() {
  const host = document.createElement("div")
  document.body.append(host)
  disposers.push(render(() => createComponent(ToastViewport, {}) as never, host))
}

/** 可控 FileReader:readAsDataURL 挂起,直到测试显式 release —— 复刻「附件还在读盘」那段窗口。 */
class PendingFileReader {
  static pending: PendingFileReader[] = []
  onload: (() => void) | null = null
  onerror: (() => void) | null = null
  onabort: (() => void) | null = null
  error: unknown = null
  result: string | null = null
  readAsDataURL() {
    PendingFileReader.pending.push(this)
  }
  release(url: string) {
    this.result = url
    this.onload?.()
  }
  abort() {
    this.onabort?.()
  }
}
function gateDefaultWorkspace() {
  let resolve!: (dir: string) => void
  const promise = new Promise<string>((next) => (resolve = next))
  defaultWorkspaceGate = { promise, resolve }
  return defaultWorkspaceGate
}
function pasteFile(el: HTMLTextAreaElement, file: File) {
  const event = new Event("paste", { bubbles: true, cancelable: true })
  Object.defineProperty(event, "clipboardData", { value: { files: [file] } })
  el.dispatchEvent(event)
}

/** #925:上游 `createDraftRoute` 的 `promoteDraft` 按 **`props.draft.server` 晋升那一刻的值**建
 *  session tab 并导航(packages/codepuppy-app/src/app.tsx:272-277)—— 这里如实照抄那次读取并记下来。
 *  它就是「打开的是哪台机器」的决定值:断言落在它身上,而不是某个内部 memo。 */
const promoteCalls: Array<{ server: string; sessionId: string }> = []
function DraftLeaf(props: { projects: CodePuppyProjectsApi; draftId?: string; serverKey?: () => string | undefined }) {
  // 上游 createDraftRoute 的 keyed 包装(packages/codepuppy-app/src/app.tsx):server/directory 变 ⇒ 整叶重挂。
  return createComponent(solid.Show, {
    get when() {
      return `${draft().server}\0${draft().directory}`
    },
    keyed: true,
    get children() {
      return createComponent(CodePuppyNewSession, {
        projects: props.projects,
        // #891:生产由 index.tsx 的 `projectsServerKey` 供给(store 的 baseUrl 反查),这里同源:
        // 这份 `projects` 连的就是 STORE_SERVER_KEY(#925 的用例用自己的 key 覆盖,两组字面量
        // 互不相同 —— 写死单值的实现过不了)。
        serverKey: props.serverKey ?? (() => STORE_SERVER_KEY),
        draftId: props.draftId ?? "draft-1",
        promoteDraft: (session: { sessionId: string }) => {
          promoteCalls.push({ server: draft().server, sessionId: session.sessionId })
          handoffDirectories.push(windowWorkspaceStore.useWindowWorkspace().lastSessionDirectory(session.sessionId))
        },
      })
    },
  })
}

beforeEach(() => {
  terminalSurface = undefined
  setDockMessages([])
  installApi()
  newSessionDraftStash.resetForTests()
  updateDraftCalls.splice(0)
  startChatCalls.splice(0)
  startChatOptions.splice(0)
  promptAsyncCalls.splice(0)
  commandListEntries = []
  sessionCommandCalls.splice(0)
  resetSessionSlashOrigins()
  navigateCalls.splice(0)
  startChatGate = undefined
  pickerCalls.splice(0)
  pickedDirectory = undefined
  defaultWorkspaceGate = undefined
  setLiveDrafts(["draft-1"])
  setDraft({ server: STORE_SERVER_KEY, directory: "/ws/a" })
  promoteCalls.splice(0)
  realTabs = undefined
  handoffDirectories.splice(0)
  landedReads.splice(0)
  landedMessages.clear()
  resetLaunchesForTests()
  setSandboxStateForTests(undefined)
  resetWorkspaceWritableForTests()
  // DESIGN-v033-core-reliability §4.2(#1920):首页 chip 的显式选择住在窗口级 store,跨挂载存活;每条用例是一个新窗口。
  resetWindowWorkspaceForTests()
  document.body.replaceChildren()
})

afterEach(() => {
  disposers.splice(0).reverse().forEach((dispose) => dispose())
  setComposerModel(null)
  setComposerAgent(null)
  resetComposerModelProjection()
  // #891:档位/只读档的作用域登记是**模块级**的,跨用例会串(与 signal 本身同理)。
  resetComposerAgentScopesForTests()
  resetComposerPermScopesForTests()
  document.body.replaceChildren()
})

afterAll(() => GlobalRegistrator.unregister())

describe("desktop-ui-refresh AC-02 新对话页右栏", () => {
  test("顶栏右栏开关打开后,新对话页(与首页同组件)出现文件 / 终端右栏;关上即消失", async () => {
    const rightPanel = await import("../src/renderer/codepuppy-ui/session-workspace/right-panel-state")
    rightPanel.setRightPanelOpen(false)
    const host = mount(() => createComponent(DraftLeaf, { projects: projectsApi([project("alpha-code", "/ws/a")]) }))
    await flush()
    expect(host.querySelector("[data-codepuppy-session-rail-host]")).toBeNull()
    rightPanel.setRightPanelOpen(true)
    await flush()
    await flush()
    const tabs = [...host.querySelectorAll(".pv-rail-root .ui-tab")].map((tab) => tab.textContent)
    expect(tabs).toEqual(["文件", "终端"])
    rightPanel.setRightPanelOpen(false)
    await flush()
    expect(host.querySelector("[data-codepuppy-session-rail-host]")).toBeNull()
  })
})

describe("REQ-126 CODE-D 新对话页工作区选择器", () => {
  test("选中项目 ⇒ draft 目录真的换了(updateDraft 收到新目录,页面随之改显示)", async () => {
    const host = mount(() => createComponent(DraftLeaf, { projects: projectsApi([project("alpha-code", "/ws/a"), project("beta", "/ws/b")]) }))
    await flush()
    expect(chipButton(host).textContent).toContain("alpha-code")

    await openChipAndPick(host, "beta")

    expect(updateDraftCalls).toEqual([{ draftID: "draft-1", patch: { directory: "/ws/b" } }])
    expect(draft().directory).toBe("/ws/b")
    expect(chipButton(host).textContent).toContain("beta")
    // BR-03:标题不再带项目名,工作区只在 chip 里显示。
    expect(host.querySelector("h1")?.textContent).not.toContain("beta")
  })

  test("「打开项目…」选到的新目录同样即时生效(未注册项目走路径末段标签)", async () => {
    pickedDirectory = "/ws/fresh-dir"
    const host = mount(() => createComponent(DraftLeaf, { projects: projectsApi([project("alpha-code", "/ws/a")]) }))
    await flush()

    chipButton(host).click()
    await flush()
    popItems(host).at(-1)!.click() // 「打开项目…」永远是最后一项
    await flush()
    await flush()

    expect(pickerCalls).toHaveLength(1)
    expect(updateDraftCalls).toEqual([{ draftID: "draft-1", patch: { directory: "/ws/fresh-dir" } }])
    expect(chipButton(host).textContent).toContain("fresh-dir")
  })

  test("未显式选择(draft 无目录)⇒ chip 与标题都显示默认对话目录 ~/Alpha", async () => {
    setDraft({ server: STORE_SERVER_KEY, directory: "" })
    const host = mount(() => createComponent(DraftLeaf, { projects: projectsApi([project("alpha-code", "/ws/a")]) }))
    await flush()
    await flush()

    // 默认工作区在界面上一个名字「Code Puppy」(不是目录末段)
    expect(chipButton(host).textContent).toContain("Code Puppy")
    expect(chipButton(host).textContent).not.toContain("alpha-code")
    expect(host.querySelector("h1")?.textContent).not.toContain("Alpha")
    // 默认对话目录未注册为项目 ⇒ 它作为常驻首项出现在列表里,选中态在它身上。
    chipButton(host).click()
    await flush()
    expect(popItems(host)[0]?.className).toContain("is-on")
  })
})

describe("#1590 新对话页:配置失效提示、标题与准备中占位", () => {
  // 返回值取自 main `ext-config.ts` `configHealth()` 语法错分支的真实形状。
  const BROKEN = {
    broken: true,
    reason: "配置文件存在语法错误,引擎会忽略整份配置",
    path: "/Users/tester/.config/opencode/opencode.json",
  }
  const openPathCalls: string[] = []
  /** 在共享桩之上补 `ext.configHealth` 与可观察的 `openPath`;composer 会读的三个 ext 方法给空值。 */
  function installConfigHealth(health: { broken: boolean; reason?: string; path?: string }) {
    installPreloadStub(
      { catalog, account: accountSummary, providerKeys, auth: { status: "logged-in", mode: "platform" } },
      {},
      {
        openPath: (target: string) => openPathCalls.push(target),
        workspaceDefaultDir: () => Promise.resolve(DEFAULT_WORKSPACE),
        openDirectoryPicker: async () => undefined,
        contracts: { health: async () => null, subscribe: () => () => {} },
        ext: {
          configHealth: async () => health,
          builtinRead: async () => null,
          listInstalls: async () => null,
          factorySkillIds: async () => null,
        },
      },
    )
  }
  const banners = (host: HTMLElement) => Array.from(host.querySelectorAll<HTMLElement>(".a-banner"))

  afterEach(async () => {
    // 健康信号是模块级的:恢复成健康,别把「失效」串到后面的用例。
    installConfigHealth({ broken: false })
    await refreshConfigHealth()
    openPathCalls.splice(0)
  })

  test("AC1:配置失效 ⇒ 新对话页显示与首页相同的提示条,「打开配置」以配置路径调用 openPath", async () => {
    installConfigHealth(BROKEN)
    const host = mount(() => createComponent(DraftLeaf, { projects: projectsApi([project("alpha-code", "/ws/a")]) }))
    await flush()
    await flush()

    const banner = banners(host).find((el) => el.textContent?.includes(zh["codepuppy.home.configBroken"]))
    expect(banner).toBeDefined()
    expect(banner!.textContent).toContain(BROKEN.reason)
    const action = Array.from(banner!.querySelectorAll("button")).find((b) => b.textContent === zh["codepuppy.home.openConfig"])!
    action.click()
    expect(openPathCalls).toEqual([BROKEN.path])
  })

  test("AC1 同一组件:首页在同一信号下渲染逐字相同的提示条", async () => {
    installConfigHealth(BROKEN)
    const newSession = mount(() => createComponent(DraftLeaf, { projects: projectsApi([project("alpha-code", "/ws/a")]) }))
    const home = mount(() => createComponent(CodePuppyHome, { projects: projectsApi([project("alpha-code", "/ws/a")]), serverKey: () => STORE_SERVER_KEY }))
    await flush()
    await flush()

    const configBanner = (host: HTMLElement) =>
      banners(host).find((el) => el.textContent?.includes(zh["codepuppy.home.configBroken"]))?.outerHTML
    expect(configBanner(newSession)).toBeDefined()
    expect(configBanner(newSession)).toBe(configBanner(home))
  })

  test("AC1 负对照:配置健康 ⇒ 不渲染提示条", async () => {
    installConfigHealth({ broken: false, path: BROKEN.path })
    const host = mount(() => createComponent(DraftLeaf, { projects: projectsApi([project("alpha-code", "/ws/a")]) }))
    await flush()
    await flush()

    expect(host.textContent).not.toContain(zh["codepuppy.home.configBroken"])
  })

  test("两页共用健康信号:先挂首页再挂新对话页,卸掉首页后新对话页仍在定时刷新;最后一个卸载才停", async () => {
    // 只接管 5 分钟那一条轮询(按周期认),其余定时器照常走真的。
    const realSet = globalThis.setInterval
    const realClear = globalThis.clearInterval
    const polls = new Map<unknown, () => void>()
    globalThis.setInterval = ((fn: () => void, ms?: number, ...rest: unknown[]) => {
      if (ms !== 5 * 60_000) return realSet(fn, ms, ...rest)
      const id = Symbol("config-health-poll")
      polls.set(id, fn)
      return id
    }) as typeof setInterval
    globalThis.clearInterval = ((id: unknown) => {
      if (polls.delete(id)) return
      realClear(id as never)
    }) as typeof clearInterval
    try {
      let calls = 0
      installConfigHealth({ broken: false })
      const ext = (window as unknown as { api: { ext: { configHealth: () => Promise<unknown> } } }).api.ext
      const original = ext.configHealth
      ext.configHealth = async () => {
        calls += 1
        return original()
      }
      const homeHost = document.createElement("div")
      document.body.append(homeHost)
      const disposeHome = render(
        () => createComponent(CodePuppyHome, { projects: projectsApi([project("alpha-code", "/ws/a")]), serverKey: () => STORE_SERVER_KEY }) as never,
        homeHost,
      )
      const sessionHost = document.createElement("div")
      document.body.append(sessionHost)
      const disposeSession = render(
        () => createComponent(DraftLeaf, { projects: projectsApi([project("alpha-code", "/ws/a")]) }) as never,
        sessionHost,
      )
      await flush()
      expect(polls.size).toBe(1)

      disposeHome()
      await flush()
      // 新对话页还挂着:轮询必须还在,并且真的去问了一次。
      expect(polls.size).toBe(1)
      const before = calls
      for (const poll of polls.values()) poll()
      await flush()
      expect(calls).toBe(before + 1)

      disposeSession()
      await flush()
      expect(polls.size).toBe(0)
    } finally {
      globalThis.setInterval = realSet
      globalThis.clearInterval = realClear
    }
  })

  test("AC2(BR-03):标题为「我们要处理什么？」,不带「新对话 — 项目名」", async () => {
    const host = mount(() => createComponent(DraftLeaf, { projects: projectsApi([project("alpha-code", "/ws/a")]) }))
    await flush()

    expect(host.querySelector("h1")?.textContent).toBe("我们要处理什么？")
  })

  test("AC3:新对话目录未就绪 ⇒ 中性占位「正在准备新对话…」,不渲染警告条", async () => {
    setDraft({ server: STORE_SERVER_KEY, directory: "" })
    const host = mount(() => createComponent(DraftLeaf, { projects: projectsApi([project("alpha-code", "/ws/a")]) }))
    await flush()
    await flush()

    const placeholder = host.querySelector<HTMLElement>("[data-codepuppy-new-session-preparing]")
    expect(placeholder?.textContent).toBe("正在准备新对话…")
    expect(placeholder?.getAttribute("role")).toBe("status")
    expect(banners(host)).toHaveLength(0)
    expect(textarea(host)).toBeNull()
  })

  test("AC3 负对照:目录就绪 ⇒ 不显示占位,输入框在", async () => {
    const host = mount(() => createComponent(DraftLeaf, { projects: projectsApi([project("alpha-code", "/ws/a")]) }))
    await flush()

    expect(host.querySelector("[data-codepuppy-new-session-preparing]")).toBeNull()
    expect(textarea(host)).not.toBeNull()
  })

  test("AC4:输入框四处提示文案与批准稿 #home 表一致", () => {
    expect(zh["codepuppy.composer.assemble"]).toBe("添加附件、计划模式或助手")
    expect(zh["codepuppy.composer.effortTitle"]).toBe("推理强度")
    expect(zh["codepuppy.composer.effortChainPending"]).toBe("模型读取中")
    expect(zh["codepuppy.composer.engineDefault"]).toBe("由模型决定")
  })
})

describe("REQ-126 CODE-D 切目录不吞内容(真重挂)", () => {
  test("文本 / mention / 附件在切目录后仍在,且是**切换前那一刻**的内容", async () => {
    // 先播种一份「已在输入」的草稿(经暂存注入 —— 这是 mention/附件唯一能被真实置入的入口),
    // 再在 UI 上**改动**它:改文本 + 删掉一个附件。若写穿捕获没生效,重挂后回来的会是播种的
    // 原样(两个附件 + 旧文本),断言就红 —— 这条不是自证。
    newSessionDraftStash.capture("draft-1", {
      text: "看下 @src/a.ts",
      mentions: [mention],
      attachments: [attachment("att-1", "one.png"), attachment("att-2", "two.png")],
      pendingReads: [],
    })
    const host = mount(() => createComponent(DraftLeaf, { projects: projectsApi([project("alpha-code", "/ws/a"), project("beta", "/ws/b")]) }))
    await flush()

    const before = textarea(host)!
    expect(before.value).toBe("看下 @src/a.ts")
    expect(attachmentNames(host)).toEqual(["one.png", "two.png"])

    type(before, "看下 @src/a.ts 的登录分支")
    host.querySelectorAll<HTMLButtonElement>(".a-comp-att .a-comp-att-x")[1]!.click()
    await flush()
    expect(attachmentNames(host)).toEqual(["one.png"])

    await openChipAndPick(host, "beta")

    const after = textarea(host)!
    expect(after).not.toBe(before) // 真发生了重挂(否则下面的断言什么也不证明)
    expect(draft().directory).toBe("/ws/b")
    expect(after.value).toBe("看下 @src/a.ts 的登录分支")
    expect(attachmentNames(host)).toEqual(["one.png"])
  })

  test("重挂后提交:mention 与附件真的随请求发出去(不是只留在框里)", async () => {
    newSessionDraftStash.capture("draft-1", {
      text: "看下 @src/a.ts",
      mentions: [mention],
      attachments: [attachment("att-1", "one.png")],
      pendingReads: [],
    })
    const host = mount(() => createComponent(DraftLeaf, { projects: projectsApi([project("alpha-code", "/ws/a"), project("beta", "/ws/b")]) }))
    await flush()
    type(textarea(host)!, "看下 @src/a.ts 现在")
    await flush()

    await openChipAndPick(host, "beta")

    const form = textarea(host)!
    expect(form.value).toBe("看下 @src/a.ts 现在")
    // 直接驱动真实提交路径(Enter),断言引擎侧真的收到 mention part 与附件 part。
    form.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }))
    for (let i = 0; i < 10_000 && startChatCalls.length === 0; i++) await flush()

    expect(startChatCalls).toHaveLength(1)
    expect(startChatCalls[0]!.directory).toBe("/ws/b")
    expect(startChatCalls[0]!.parts).toEqual([
      { type: "file", mime: "text/plain", url: "file:///ws/b/src/a.ts", filename: "a.ts" },
      { type: "file", mime: "image/png", url: "data:image/png;base64,att-1", filename: "one.png" },
    ])
  })

  test("20,001 字切目录后一字不少(暂存不得有任何长度帽)", async () => {
    const host = mount(() => createComponent(DraftLeaf, { projects: projectsApi([project("alpha-code", "/ws/a"), project("beta", "/ws/b")]) }))
    await flush()
    const long = "字".repeat(20_001)
    const before = textarea(host)!
    type(before, long)
    await flush()

    await openChipAndPick(host, "beta")

    const after = textarea(host)!
    expect(after).not.toBe(before) // 真重挂
    expect(after.value.length).toBe(20_001) // 先报长度:截断时的失败信息才读得懂
    expect(after.value).toBe(long)
  })

  test("附件还在读盘时切目录被拦下并明确提示;读完再切,附件跟着走", async () => {
    mountToasts()
    const realFileReader = globalThis.FileReader
    ;(globalThis as { FileReader: unknown }).FileReader = PendingFileReader
    try {
      const host = mount(() => createComponent(DraftLeaf, { projects: projectsApi([project("alpha-code", "/ws/a"), project("beta", "/ws/b")]) }))
      await flush()
      const before = textarea(host)!
      type(before, "看这张图")
      pasteFile(before, new File(["png-bytes"], "shot.png", { type: "image/png" }))
      await flush()
      expect(PendingFileReader.pending).toHaveLength(1) // 读取真的挂起了
      expect(attachmentNames(host)).toEqual([]) // 此刻附件还不在 composer 里

      // 挂起期间切目录:必须被拦下(draft 目录没变、没重挂),且用户看得到原因。
      chipButton(host).click()
      await flush()
      popItems(host).find((button) => (button.textContent ?? "").includes("beta"))!.click()
      await flush()
      await flush()
      expect(updateDraftCalls).toEqual([])
      expect(draft().directory).toBe("/ws/a")
      expect(textarea(host)).toBe(before) // 没重挂
      expect(toastTitles()).toContain(zh["codepuppy.newSession.attachmentReadPending"])

      // 读完 → 附件落位 → 再切,这次放行且附件随之走。
      PendingFileReader.pending.splice(0)[0]!.release("data:image/png;base64,shot")
      await flush()
      await flush()
      expect(attachmentNames(host)).toEqual(["shot.png"])

      await openChipAndPick(host, "beta")
      expect(draft().directory).toBe("/ws/b")
      expect(textarea(host)).not.toBe(before)
      expect(textarea(host)!.value).toBe("看这张图")
      expect(attachmentNames(host)).toEqual(["shot.png"])
    } finally {
      ;(globalThis as { FileReader: unknown }).FileReader = realFileReader
      PendingFileReader.pending.splice(0)
    }
  })

  test("附件读取被 abort 后,工作区切换必须恢复可用(不能永久锁死)", async () => {
    mountToasts()
    const realFileReader = globalThis.FileReader
    ;(globalThis as { FileReader: unknown }).FileReader = PendingFileReader
    try {
      const host = mount(() => createComponent(DraftLeaf, { projects: projectsApi([project("alpha-code", "/ws/a"), project("beta", "/ws/b")]) }))
      await flush()
      const before = textarea(host)!
      type(before, "读到一半被取消")
      pasteFile(before, new File(["png-bytes"], "shot.png", { type: "image/png" }))
      await flush()
      expect(PendingFileReader.pending).toHaveLength(1)

      PendingFileReader.pending.splice(0)[0]!.abort() // 只触发 onabort,不 load 不 error
      await flush()
      await flush()

      await openChipAndPick(host, "beta") // 计数必须已归零,否则这里被永久拦住
      expect(updateDraftCalls).toEqual([{ draftID: "draft-1", patch: { directory: "/ws/b" } }])
      expect(draft().directory).toBe("/ws/b")
      expect(textarea(host)!.value).toBe("读到一半被取消") // 文本照常保住
    } finally {
      ;(globalThis as { FileReader: unknown }).FileReader = realFileReader
      PendingFileReader.pending.splice(0)
    }
  })

  test("#663 读盘未完成时**离开 draft**:读完的附件仍随这条 draft 一起取回", async () => {
    // 与上一条的区别就是本票的全部内容:那条走工作区 chip(有拦截),这条**根本不碰 chip**,
    // 直接离开 draft 去另一条 draft —— 导航拦不住,只能让读完的结果自己找回 draft。
    const realFileReader = globalThis.FileReader
    ;(globalThis as { FileReader: unknown }).FileReader = PendingFileReader
    try {
      const api = projectsApi([project("alpha-code", "/ws/a")])
      setLiveDrafts(["draft-1", "draft-2"])
      const host = mount(() => createComponent(DraftLeaf, { projects: api, draftId: "draft-1" }))
      await flush()
      const before = textarea(host)!
      type(before, "读盘中的附件")
      pasteFile(before, new File(["png-bytes"], "lost.png", { type: "image/png" }))
      await flush()
      expect(PendingFileReader.pending).toHaveLength(1) // 读取真的挂起了
      expect(attachmentNames(host)).toEqual([]) // 此刻附件还不在 composer 里

      // 离开 draft-1(切到 draft-2):叶被卸载,cleanup 这一刻只看得见文本。
      disposers.pop()!()
      const other = mount(() => createComponent(DraftLeaf, { projects: api, draftId: "draft-2" }))
      await flush()
      expect(textarea(other)!.value).toBe("") // 另一条 draft 不该串味
      expect(attachmentNames(other)).toEqual([])

      // 读盘现在才完成 —— 只有已卸载的那个实例在等它。
      PendingFileReader.pending.splice(0)[0]!.release("data:image/png;base64,lost")
      await flush()
      await flush()
      expect(attachmentNames(other)).toEqual([]) // 迟到的结果不许漏进别的 draft

      // 回到 draft-1:文本和附件都必须在。
      disposers.pop()!()
      const revisit = mount(() => createComponent(DraftLeaf, { projects: api, draftId: "draft-1" }))
      await flush()
      expect(textarea(revisit)!.value).toBe("读盘中的附件")
      expect(attachmentNames(revisit)).toEqual(["lost.png"])

      // 判据不止「框里看得见」:真提交一次,断言这份附件真的随请求发出去了。
      textarea(revisit)!.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }))
      for (let i = 0; i < 10_000 && startChatCalls.length === 0; i++) await flush()
      expect(startChatCalls).toHaveLength(1)
      expect(startChatCalls[0]!.parts).toEqual([
        { type: "file", mime: "image/png", url: "data:image/png;base64,lost", filename: "lost.png" },
      ])
    } finally {
      ;(globalThis as { FileReader: unknown }).FileReader = realFileReader
      PendingFileReader.pending.splice(0)
    }
  })

  test("#663 读盘期间「离开 → 读完前就回来 → 再离开 → 再回来」:附件一次都不许丢", async () => {
    // 上一条覆盖的是「读完之后才回来」。这条是它的对偶:回来得**比读完早**。此时新实例已经把
    // 暂存取走了 —— 若读盘结果只会写回发起它的那个(已卸载的)实例,它就永远追不上活着的这个,
    // 下一次离开时活实例那份「没有附件」的快照会把它覆盖掉,于是永久静默丢失。
    const realFileReader = globalThis.FileReader
    ;(globalThis as { FileReader: unknown }).FileReader = PendingFileReader
    try {
      const api = projectsApi([project("alpha-code", "/ws/a")])
      const host = mount(() => createComponent(DraftLeaf, { projects: api, draftId: "draft-1" }))
      await flush()
      const before = textarea(host)!
      type(before, "读盘中的附件")
      pasteFile(before, new File(["png-bytes"], "lost.png", { type: "image/png" }))
      await flush()
      expect(PendingFileReader.pending).toHaveLength(1)
      expect(attachmentNames(host)).toEqual([])

      // ① 离开 draft-1(读盘仍挂起)
      disposers.pop()!()
      // ② 读完**之前**就回到 draft-1:新实例接手这条 draft,文本回来了、附件还在路上。
      const back = mount(() => createComponent(DraftLeaf, { projects: api, draftId: "draft-1" }))
      await flush()
      expect(textarea(back)!.value).toBe("读盘中的附件")
      expect(attachmentNames(back)).toEqual([])

      // ③ 现在才读完:结果必须落到**当前活着的这个实例**,而不是那个已卸载的发起者。
      PendingFileReader.pending.splice(0)[0]!.release("data:image/png;base64,lost")
      await flush()
      await flush()
      expect(attachmentNames(back)).toEqual(["lost.png"])

      // ④ 再离开、⑤ 再回来:附件仍在(活实例的快照本来就含它,没有谁来覆盖)。
      disposers.pop()!()
      const revisit = mount(() => createComponent(DraftLeaf, { projects: api, draftId: "draft-1" }))
      await flush()
      expect(textarea(revisit)!.value).toBe("读盘中的附件")
      expect(attachmentNames(revisit)).toEqual(["lost.png"])

      // 判据不止「框里看得见」:真提交一次,断言这份附件真的随请求发出去了。
      textarea(revisit)!.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }))
      for (let i = 0; i < 10_000 && startChatCalls.length === 0; i++) await flush()
      expect(startChatCalls).toHaveLength(1)
      expect(startChatCalls[0]!.parts).toEqual([
        { type: "file", mime: "image/png", url: "data:image/png;base64,lost", filename: "lost.png" },
      ])
    } finally {
      ;(globalThis as { FileReader: unknown }).FileReader = realFileReader
      PendingFileReader.pending.splice(0)
    }
  })

  test("关掉的 draft 不再永久占着暂存(按 tabs 里还活着的 draft 剪枝)", async () => {
    const api = projectsApi([project("alpha-code", "/ws/a")])
    setLiveDrafts(["draft-1", "draft-2"])
    for (const draftId of ["draft-1", "draft-2"]) {
      const host = mount(() => createComponent(DraftLeaf, { projects: api, draftId }))
      await flush()
      type(textarea(host)!, `${draftId} 的内容`)
      await flush()
      disposers.pop()!()
    }
    // 用户把 draft-1 关掉(上游只清 tabs,不通知暂存)
    setLiveDrafts(["draft-2"])

    // 回到还活着的 draft-2:它自己的内容必须在,而 draft-1 的条目已被剪掉。
    const host = mount(() => createComponent(DraftLeaf, { projects: api, draftId: "draft-2" }))
    await flush()
    expect(textarea(host)!.value).toBe("draft-2 的内容")
    expect(newSessionDraftStash.restore("draft-1")).toBeUndefined()
  })

  test("9 个 draft 依次输入后回到第 1 个,内容还在(暂存不得有容量帽)", async () => {
    const api = projectsApi([project("alpha-code", "/ws/a")])
    for (let i = 1; i <= 9; i++) {
      const host = mount(() => createComponent(DraftLeaf, { projects: api, draftId: `draft-${i}` }))
      await flush()
      type(textarea(host)!, `第 ${i} 个草稿`)
      await flush()
      disposers.pop()!() // 离开这个 draft(卸载 = 捕获)
    }
    const revisit = mount(() => createComponent(DraftLeaf, { projects: api, draftId: "draft-1" }))
    await flush()
    expect(textarea(revisit)!.value).toBe("第 1 个草稿")
  })

  test("发出去之后不复活:提交成功再回到同一个 draft,composer 是空的", async () => {
    const api = projectsApi([project("alpha-code", "/ws/a")])
    const host = mount(() => createComponent(DraftLeaf, { projects: api }))
    await flush()
    type(textarea(host)!, "这条已经发出去了")
    await flush()
    textarea(host)!.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }))
    for (let i = 0; i < 10_000 && startChatCalls.length === 0; i++) await flush()
    expect(startChatCalls).toHaveLength(1)

    disposers.pop()!() // 晋升 = 叶被换掉(卸载)
    const revisit = mount(() => createComponent(DraftLeaf, { projects: api }))
    await flush()
    expect(textarea(revisit)!.value).toBe("")
  })

  test("用户自己清空 ⇒ 切目录后仍然是空的(暂存不复活已删内容)", async () => {
    newSessionDraftStash.capture("draft-1", { text: "早先输入的", mentions: [], attachments: [], pendingReads: [] })
    const host = mount(() => createComponent(DraftLeaf, { projects: projectsApi([project("alpha-code", "/ws/a"), project("beta", "/ws/b")]) }))
    await flush()
    expect(textarea(host)!.value).toBe("早先输入的")

    type(textarea(host)!, "")
    await flush()
    await openChipAndPick(host, "beta")

    expect(textarea(host)!.value).toBe("")
  })
})

describe("REQ-126 CODE-D 首页:chip 抽取行为保持 + 默认落 ~/Alpha", () => {
  test("未显式选择 ⇒ chip 与真实提交目标都是默认对话目录(不是第一个项目)", async () => {
    const host = mount(() =>
      createComponent(CodePuppyHome, {
        projects: projectsApi([project("alpha-code", "/ws/a"), project("beta", "/ws/b")]),
        serverKey: () => STORE_SERVER_KEY,
      }),
    )
    await flush()
    await flush()

    // ADR-025 2026-07-28 改判:有项目的既有用户也一样,未显式选 ⇒ ~/Alpha。
    // 默认工作区在界面上一个名字「Code Puppy」(不是目录末段)
    expect(chipButton(host).textContent).toContain("Code Puppy")
    expect(chipButton(host).textContent).not.toContain("alpha-code")

    type(textarea(host)!, "开工")
    await flush()
    textarea(host)!.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }))
    for (let i = 0; i < 10_000 && startChatCalls.length === 0; i++) await flush()

    // 判据是**真实提交目标**,不只是 chip 显示:显示对了而提交仍落旧项目才是最坏的假绿。
    expect(startChatCalls).toHaveLength(1)
    expect(startChatCalls[0]!.directory).toBe(DEFAULT_WORKSPACE)
  })

  test("默认目录还没解析出来时:不得拿第一个项目当提交目标(AC5 时序缺口)", async () => {
    mountToasts()
    const gate = gateDefaultWorkspace() // workspaceDefaultDir 保持未决
    const host = mount(() =>
      createComponent(CodePuppyHome, {
        projects: projectsApi([project("alpha-code", "/ws/a"), project("beta", "/ws/b")]),
        serverKey: () => STORE_SERVER_KEY,
      }),
    )
    await flush()
    await flush()
    expect(chipButton(host).textContent).not.toContain("alpha-code")

    type(textarea(host)!, "别开错项目")
    await flush()
    textarea(host)!.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }))
    for (let i = 0; i < 20; i++) await flush()

    // 判据是**真实提交目标**:未解析期间一条都不许发出去,且用户看得到「需要工作区」提示。
    expect(startChatCalls).toEqual([])
    expect(toastTitles()).toContain(zh["codepuppy.home.workspaceRequired"])

    // 解析回来后照常可发,落点是默认对话目录。
    gate.resolve(DEFAULT_WORKSPACE)
    for (let i = 0; i < 20; i++) await flush()
    textarea(host)!.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }))
    for (let i = 0; i < 10_000 && startChatCalls.length === 0; i++) await flush()
    expect(startChatCalls).toHaveLength(1)
    expect(startChatCalls[0]!.directory).toBe(DEFAULT_WORKSPACE)
  })

  // 首页挂上时默认目录常常还在解析。命令 / 助手清单不带目录去问,引擎就为它自己的临时目录起一整套实例和远端连接器,
  // 而那个目录谁也没打开过。按目录问的读取要等到目录确定,确定后问的正是这个目录。
  test("默认目录还没解析出来时,输入框不按目录问命令与助手;解析后只问默认对话目录", async () => {
    const gate = gateDefaultWorkspace()
    const asked: string[] = []
    const projects = projectsApi([project("alpha-code", "/ws/a")])
    const base = projects.sdk() as unknown as { api: Record<string, unknown> }
    const sdk = {
      ...base,
      api: { ...base.api, agent: { list: async (input?: { location?: { directory?: string } }) => (asked.push(`agents ${input?.location?.directory ?? "(no directory)"}`), { data: [] }) } },
      catalog: { commands: async (directory?: string) => (asked.push(`commands ${directory ?? "(no directory)"}`), []) },
    }
    const host = mount(() => createComponent(CodePuppyHome, { projects: { ...projects, sdk: () => sdk as never }, serverKey: () => STORE_SERVER_KEY }))
    for (let i = 0; i < 5; i++) await flush()
    // 打开斜杠菜单会重新拉命令:目录未定时同样不能问。
    type(textarea(host)!, "/")
    for (let i = 0; i < 5; i++) await flush()
    expect(asked).toEqual([])

    type(textarea(host)!, "")
    gate.resolve(DEFAULT_WORKSPACE)
    for (let i = 0; i < 10_000 && asked.length < 2; i++) await flush()
    expect(asked.toSorted()).toEqual([`agents ${DEFAULT_WORKSPACE}`, `commands ${DEFAULT_WORKSPACE}`])
  })

  // #2000 item 21 (K2), Codex review of 86e9357844: home tells the window the folder it works in — nothing while the default is
  // still resolving, then the default, then a folder the user explicitly picks — so the window's view lease, background problem
  // watcher and Customization Center use that one folder instead of each deriving its own.
  test("首页把它所在的目录交给窗口:默认目录解析前不给,解析后是默认对话目录,显式选了别的就是那一个", async () => {
    const gate = gateDefaultWorkspace()
    const reported: Array<string | undefined> = []
    const props = { projects: projectsApi([project("alpha-code", "/ws/a")]), serverKey: () => STORE_SERVER_KEY, onDirectory: (directory: string | undefined) => void reported.push(directory) }
    mount(() => createComponent(CodePuppyHome, props as Parameters<typeof CodePuppyHome>[0]))
    for (let i = 0; i < 5; i++) await flush()
    expect(reported.filter((directory) => directory !== undefined)).toEqual([])

    gate.resolve(DEFAULT_WORKSPACE)
    for (let i = 0; i < 10_000 && reported.at(-1) !== DEFAULT_WORKSPACE; i++) await flush()
    expect(reported.at(-1)).toBe(DEFAULT_WORKSPACE)

    windowWorkspaceStore.useWindowWorkspace().chooseHome({ serverKey: STORE_SERVER_KEY, directory: "/ws/a" })
    for (let i = 0; i < 10_000 && reported.at(-1) !== "/ws/a"; i++) await flush()
    expect(reported.at(-1)).toBe("/ws/a")
  })

  test("chip 抽取行为保持:仍列默认工作区 + 项目 + 打开项目…,显式选中即改提交目标", async () => {
    const host = mount(() =>
      createComponent(CodePuppyHome, {
        projects: projectsApi([project("alpha-code", "/ws/a"), project("beta", "/ws/b")]),
        serverKey: () => STORE_SERVER_KEY,
      }),
    )
    await flush()
    await flush()

    chipButton(host).click()
    await flush()
    const labels = popItems(host).map((button) => button.textContent ?? "")
    // [ac#1186] 常驻首项读 `codepuppy.brand.short`,它是产品名不是目录名 —— owner 在这里看到的必须是 Code Puppy。
    // 「不含 Alpha」不能省:缺陷的用户可观察形态就是这一行写着「Alpha」,只断言含新名会漏掉两名并存。
    expect(labels[0]).toContain("Code Puppy") // 默认工作区常驻首项(未注册为项目)
    expect(labels[0]).not.toContain("Alpha")
    expect(popItems(host)[0]?.className).toContain("is-on") // 未选时选中态在它身上
    expect(labels.some((label) => label.includes("alpha-code"))).toBe(true)
    expect(labels.some((label) => label.includes("beta"))).toBe(true)
    expect(labels.at(-1)).toContain(zh["codepuppy.home.openProjectEllipsis"]) // 「打开项目…」仍在末位

    popItems(host).find((button) => (button.textContent ?? "").includes("beta"))!.click()
    await flush()
    expect(chipButton(host).textContent).toContain("beta")

    type(textarea(host)!, "开工")
    await flush()
    textarea(host)!.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }))
    for (let i = 0; i < 10_000 && startChatCalls.length === 0; i++) await flush()

    expect(startChatCalls).toHaveLength(1)
    expect(startChatCalls[0]!.directory).toBe("/ws/b") // 显式所选压过默认目录
  })
})

/* ── #891 新会话开局档位登记的钥匙,取自**建这个会话的那个 server** ────────────────────
   首页与新对话页发第一条走的是 `props.projects.startChat` —— 会话就建在**那份 store 连着的
   server** 上。它的 canonical 身份第一段因此是那个 server 的 key,而不是壳里「当前 active
   server」(`useServer().key`),也不是「建 draft 那一刻的 active server」(`tabs.draft().server`)。
   WSL/remote 下这三者不是同一个值:登记落在后两者下面,会话页按真实身份 adopt 时就永远认领
   不到 —— 用户在首页开的只读档静默消失,而他从没关过它。

   判据形制:钥匙不直接断言(那是内部形状),断言的是**用户可观察的结果** —— 会话页把开局
   档位/只读档接过来没有。写入走首页的生产提交路径,读取走会话页的生产 `SessionComposerMount`
   (它自己按 canonical 身份算钥匙),两侧都不是测试拼的等价链。

   本文件里 ACTIVE_SERVER_KEY ≠ STORE_SERVER_KEY 是**故意**的:任一叶回头去读 active server
   或 draft.server,下面两条当场红(已实跑,见 PR 说明)。

   (#894 复用下面这几个助手 —— 它们从本节内提到模块作用域,内容未改。) */
const planChipOf = (host: HTMLElement) => host.querySelector<HTMLButtonElement>(".a-chip-plan")
const permChipOf = (host: HTMLElement) => host.querySelector<HTMLButtonElement>(".a-chip-perm")
const readonlyItems = () =>
  [...document.body.querySelectorAll<HTMLButtonElement>('.a-pop-item[role="menuitemradio"]')].filter((item) =>
    item.textContent?.includes(zh["codepuppy.composer.permReadonly"]),
  )

/** #891/#894 都要「先挂 A 断言、卸掉、再挂 B」——共享的 disposers 只在 afterEach 收,这里要能就地卸。 */
function mountDisposable(view: () => unknown) {
  const host = document.createElement("div")
  document.body.append(host)
  const dispose = render(view as () => never, host)
  return {
    host,
    dispose: () => {
      dispose()
      host.remove()
    },
  }
}

/** 会话页那一侧的生产挂载:它自己从 identity 算 `identityKey`,再 adopt 档位/只读档。 */
function mountSessionAt(projects: CodePuppyProjectsApi, serverKey: string, sessionID: string, directory = DEFAULT_WORKSPACE) {
  return mountDisposable(() =>
    createComponent(SessionComposerMount, {
      identity: () => ({ serverKey, directory, sessionID }),
      projects,
      dock: {
        running: () => false,
       
        approvalPending: () => false,
        onSlashCommand: () => {},
      },
      drafts: createComposerDraftStash(),
    } as never),
  )
}

async function pickPerm(host: HTMLElement, mode: "ask" | "readonly" | "allow") {
  permChipOf(host)!.click()
  await flush()
  const label = { ask: zh["codepuppy.composer.permAsk"], readonly: zh["codepuppy.composer.permReadonly"], allow: zh["codepuppy.composer.permAllow"] }[mode]
  const item = [...document.querySelectorAll<HTMLButtonElement>('.a-pop-item[role="menuitemradio"]')]
    .find((item) => item.textContent?.includes(label))
  expect(item).toBeDefined()
  item!.click()
  await flush()
  expect(permChipOf(host)!.getAttribute("data-mode")).toBe(mode)
}

describe("#1657 AC1 显式档位属于当前对话", () => {
  test("#1657 audit: 新对话计划模式跨目标更新重挂,首发仍带 plan", async () => {
    const api = projectsApi([project("alpha-code", "/ws/a"), project("beta", "/ws/b")])
    const page = mountDisposable(() => createComponent(DraftLeaf, { projects: api }))
    await flush()
    const original = textarea(page.host)!
    original.dispatchEvent(new KeyboardEvent("keydown", { key: "Tab", shiftKey: true, bubbles: true, cancelable: true }))
    expect(planChipOf(page.host)).not.toBeNull()
    tabs.updateDraft("draft-1", { directory: "/ws/b" })
    for (let i = 0; i < 10_000 && textarea(page.host) === original; i++) await flush()
    expect(textarea(page.host)).not.toBe(original)
    expect(planChipOf(page.host)).not.toBeNull()
    type(textarea(page.host)!, "先给我一个方案")
    const button = () => page.host.querySelector<HTMLButtonElement>(".a-comp-send")!
    for (let i = 0; i < 10_000 && button().disabled; i++) await flush()
    expect(button().disabled).toBe(false)
    button().click()
    for (let i = 0; i < 10_000 && promoteCalls.length === 0; i++) await flush()
    expect(startChatOptions[0]).toMatchObject({ perm: "allow", agent: "plan" })
    page.dispose()
  })

  test("#1657 audit: 首页重挂保留请求审批和计划,发送后下一份首页草稿回默认", async () => {
    const api = projectsApi([project("alpha-code", "/ws/a")])
    const home = () => mountDisposable(() => createComponent(CodePuppyHome, { projects: api, serverKey: () => STORE_SERVER_KEY }))
    const first = home()
    await flush()
    textarea(first.host)!.dispatchEvent(new KeyboardEvent("keydown", { key: "Tab", shiftKey: true, bubbles: true, cancelable: true }))
    await pickPerm(first.host, "ask")
    first.dispose()
    const other = mountDisposable(() => createComponent(DraftLeaf, { projects: api }))
    await flush()
    expect(permChipOf(other.host)!.getAttribute("data-mode")).toBe("allow")
    expect(planChipOf(other.host)).toBeNull()
    other.dispose()
    const back = home()
    await flush()
    expect(permChipOf(back.host)!.getAttribute("data-mode")).toBe("ask")
    expect(planChipOf(back.host)).not.toBeNull()
    type(textarea(back.host)!, "继续")
    const button = () => back.host.querySelector<HTMLButtonElement>(".a-comp-send")!
    for (let i = 0; i < 10_000 && button().disabled; i++) await flush()
    expect(button().disabled).toBe(false)
    button().click()
    for (let i = 0; i < 10_000 && navigateCalls.length === 0; i++) await flush()
    expect(startChatOptions[0]).toMatchObject({ perm: "ask", agent: "codepuppy-ask" })
    expect(navigateCalls).toHaveLength(1)
    back.dispose()
    const fresh = home()
    await flush()
    expect(permChipOf(fresh.host)!.getAttribute("data-mode")).toBe("allow")
    expect(planChipOf(fresh.host)).toBeNull()
    fresh.dispose()
  })

  for (const mode of ["ask", "readonly"] as const) {
    test(`空草稿选择 ${mode} 后失焦、目标更新重挂,首发及新会话仍使用所选档位`, async () => {
      const api = projectsApi([project("alpha-code", "/ws/a"), project("beta", "/ws/b")])
      const page = mountDisposable(() => createComponent(DraftLeaf, { projects: api }))
      await flush()
      await pickPerm(page.host, mode)
      const original = textarea(page.host)
      window.dispatchEvent(new Event("blur"))
      document.dispatchEvent(new Event("visibilitychange"))
      // Same keyed remount as createDraftRoute when the draft's target settles/changes.
      tabs.updateDraft("draft-1", { directory: "/ws/b" })
      for (let i = 0; i < 10_000 && textarea(page.host) === original; i++) await flush()
      expect(textarea(page.host)).not.toBe(original)
      window.dispatchEvent(new Event("focus"))
      document.dispatchEvent(new Event("visibilitychange"))
      expect(permChipOf(page.host)!.getAttribute("data-mode")).toBe(mode)
      type(textarea(page.host)!, "检查 rc-w28.txt")
      const button = () => page.host.querySelector<HTMLButtonElement>(".a-comp-send")!
      for (let i = 0; i < 10_000 && button().disabled; i++) await flush()
      expect(button().disabled).toBe(false)
      button().click()
      for (let i = 0; i < 10_000 && promoteCalls.length === 0; i++) await flush()
      expect(startChatOptions[0]).toMatchObject({ perm: mode, agent: `codepuppy-${mode}` })
      expect(promoteCalls).toHaveLength(1)
      page.dispose()
      const session = mountSessionAt(api, STORE_SERVER_KEY, "session-1", "/ws/b")
      await flush()
      expect(permChipOf(session.host)!.getAttribute("data-mode")).toBe(mode)
      session.dispose()
    })
  }

  test("离开空草稿再回来保留选择,另一份新草稿不继承它", async () => {
    setLiveDrafts(["draft-1", "draft-2"])
    const api = projectsApi([project("alpha-code", "/ws/a")])
    const first = mountDisposable(() => createComponent(DraftLeaf, { projects: api, draftId: "draft-1" }))
    await flush()
    await pickPerm(first.host, "ask")
    first.dispose()
    const second = mountDisposable(() => createComponent(DraftLeaf, { projects: api, draftId: "draft-2" }))
    await flush()
    expect(permChipOf(second.host)!.getAttribute("data-mode")).toBe("allow")
    await pickPerm(second.host, "readonly")
    second.dispose()
    const back = mountDisposable(() => createComponent(DraftLeaf, { projects: api, draftId: "draft-1" }))
    await flush()
    expect(permChipOf(back.host)!.getAttribute("data-mode")).toBe("ask")
    back.dispose()
  })
})

/** 首页:开计划档 + 只读档,再真提交。顺序不能反 —— 只读档下 Shift+Tab 是 no-op。 */
async function submitFromHomeWithBothOn(
  projects: CodePuppyProjectsApi,
  serverKey: () => string | undefined = () => STORE_SERVER_KEY,
) {
  const home = mountDisposable(() => createComponent(CodePuppyHome, { projects, serverKey }))
  for (let i = 0; i < 10_000 && !textarea(home.host); i++) await flush()
  textarea(home.host)!.dispatchEvent(
    new KeyboardEvent("keydown", { key: "Tab", shiftKey: true, bubbles: true, cancelable: true }),
  )
  for (let i = 0; i < 10_000 && !planChipOf(home.host); i++) await flush()
  expect(planChipOf(home.host)).not.toBeNull()

  permChipOf(home.host)!.click()
  for (let i = 0; i < 10_000 && readonlyItems().length === 0; i++) await flush()
  readonlyItems()[0]!.click()
  for (let i = 0; i < 10_000 && permChipOf(home.host)!.getAttribute("data-mode") !== "readonly"; i++) await flush()
  expect(permChipOf(home.host)!.getAttribute("data-mode")).toBe("readonly")

  type(textarea(home.host)!, "开工")
  await flush()
  textarea(home.host)!.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }))
  for (let i = 0; i < 10_000 && startChatCalls.length === 0; i++) await flush()
  expect(startChatCalls).toHaveLength(1)
  for (let i = 0; i < 10; i++) await flush() // seed 落在 await startChat 之后
  home.dispose()
}

describe("#891 首页/新对话页:开局档位登记在 store 连着的那个 server 名下", () => {
  test("active server ≠ store 的 server 时:会话页按 store 的 server 认领得到开局档位与只读档", async () => {
    const projects = projectsApi([project("alpha-code", "/ws/a")])
    await submitFromHomeWithBothOn(projects)

    // ① 反方向先测:登记**没有**落在 active server 名下(落在那儿 = 会话页永远认领不到)。
    const wrong = mountSessionAt(projects, ACTIVE_SERVER_KEY, "session-1")
    for (let i = 0; i < 10_000 && !textarea(wrong.host); i++) await flush()
    expect(planChipOf(wrong.host)).toBeNull()
    expect(permChipOf(wrong.host)!.getAttribute("data-mode")).toBe("allow")
    wrong.dispose()

    // ② 正方向:同一个 sessionID,换成 store 真正连着的那个 server —— 两档都在。
    const right = mountSessionAt(projects, STORE_SERVER_KEY, "session-1")
    for (let i = 0; i < 10_000 && !textarea(right.host); i++) await flush()
    expect(planChipOf(right.host)).not.toBeNull()
    expect(permChipOf(right.host)!.getAttribute("data-mode")).toBe("readonly")
    right.dispose()
  })

  test("新对话页同一条线:draft.server 不是身份,登记仍在 store 的 server 名下", async () => {
    const projects = projectsApi([project("alpha-code", "/ws/a")])
    // draft 生来带 active server(上游入口的形态)。#925 收口会先钉回 projects key 并整叶重挂
    // 一次 —— 等它落定再开档位:开在旧实例上的档随重挂消失,那是收口的已知代价(内容经暂存
    // 保住,档位是 composer 实例状态),不是本用例的命题。
    setDraft({ server: ACTIVE_SERVER_KEY, directory: DEFAULT_WORKSPACE })
    const leaf = mountDisposable(() => createComponent(DraftLeaf, { projects }))
    for (let i = 0; i < 10_000 && draft().server !== STORE_SERVER_KEY; i++) await flush()
    for (let i = 0; i < 10_000 && !textarea(leaf.host); i++) await flush()

    textarea(leaf.host)!.dispatchEvent(
      new KeyboardEvent("keydown", { key: "Tab", shiftKey: true, bubbles: true, cancelable: true }),
    )
    for (let i = 0; i < 10_000 && !planChipOf(leaf.host); i++) await flush()
    expect(planChipOf(leaf.host)).not.toBeNull()

    type(textarea(leaf.host)!, "从新对话页开工")
    await flush()
    textarea(leaf.host)!.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }))
    for (let i = 0; i < 10_000 && startChatCalls.length === 0; i++) await flush()
    expect(startChatCalls).toHaveLength(1)
    for (let i = 0; i < 10; i++) await flush()
    leaf.dispose()

    const wrong = mountSessionAt(projects, ACTIVE_SERVER_KEY, "session-1") // = draft.server
    for (let i = 0; i < 10_000 && !textarea(wrong.host); i++) await flush()
    expect(planChipOf(wrong.host)).toBeNull()
    wrong.dispose()

    const right = mountSessionAt(projects, STORE_SERVER_KEY, "session-1")
    for (let i = 0; i < 10_000 && !textarea(right.host); i++) await flush()
    expect(planChipOf(right.host)).not.toBeNull()
    right.dispose()
  })

  /* #888:上面两条盯的是**钥匙对不对**;这一条盯的是**整条序列还走不走得完**。
     真实序列是「首页提交 → 会话页挂载 → 卸载 → 再挂载 → 接着发」。#891 与 #882 各自单独测
     都绿,合起来才坏:#882 把 `model.list` 的取消源从一个 10s 固定预算换成**链的生命期**
     之后,卸载/supersede 会当场把在途 listing 拒掉,而 `runModelChain` 在它的真消费者
     (`loadEngineModelsWithRetry`)之前有三个早退点 —— 早退时那条 listing 无人接,于是每一次
     「链没跑完就卸载」都留下一个**未处理拒绝**。它不改档位的值(#891 那两条用例的断言值全对),
     却让这条序列上的用例整片变红:bun 把未处理拒绝记到当前用例头上,Electron 里走全局错误上报。

     判据落在两处用户可观察的地方,少一处都不够:
     ①会话页渲染出来的 chip —— 用户看得见的那两档;
     ②会话页**真发出去**的 `session.promptAsync` 载荷 —— 显示只读而线上不带 `codepuppy-readonly`,
       用户看到的就是「只读亮着,模型照样改文件」。丢了登记时这里连 `agent` 键都不会出现
       (`buildPromptRequest` 在 perm=allow(默认档,`#1413`)+ agent=null 时不写这个字段),所以键在不在本身就是判据。
     最后再把只读放回「全部批准」(默认档),让**开局档位**(plan)也走一次线 —— 只读会压过手选档位,
     不解除它,plan 永远只在 chip 上、不在载荷里。

     ⚠️ 步骤 ② 的位置是实测定下来的,不能挪:卸载必须发生在**模型链还在飞**的时候,而且后面
     还得有 await。链已 ready 之后再卸载抓不到(那一刻没有在途请求),把卸载写在用例最后一行
     也抓不到(拒绝落在用例窗口之外)—— 两种写法在还原修复后都**照样全绿**,是假绿。 */
  test("首页提交 → 会话页挂载 → 链未收敛就卸载 → 再挂载:开局档位与只读档整条序列不掉(chip + promptAsync 载荷)", async () => {
    const projects = projectsApi([project("alpha-code", "/ws/a")])
    await submitFromHomeWithBothOn(projects) // 内部结尾就是首页 composer 的真实卸载
    expect(startChatCalls[0]!.directory).toBe(DEFAULT_WORKSPACE)

    // ① 跳进会话页:两档立刻就在(chip 是用户唯一看得见的那一面)。
    const glance = mountSessionAt(projects, STORE_SERVER_KEY, "session-1")
    for (let i = 0; i < 10_000 && !textarea(glance.host); i++) await flush()
    expect(planChipOf(glance.host)).not.toBeNull()
    expect(permChipOf(glance.host)!.getAttribute("data-mode")).toBe("readonly")

    // ② 模型链还没收敛就把会话页卸掉(切标签页 / 切回列表 —— 生产上最常见的那一刻)。
    glance.dispose()
    for (let i = 0; i < 5; i++) await flush()

    // ③ 回到会话页:两档还在。
    const session = mountSessionAt(projects, STORE_SERVER_KEY, "session-1")
    for (let i = 0; i < 10_000 && !textarea(session.host); i++) await flush()
    expect(planChipOf(session.host)).not.toBeNull()
    expect(permChipOf(session.host)!.getAttribute("data-mode")).toBe("readonly")

    // ④ 线上:第一条后续消息带着 codepuppy-readonly 真发出去。
    const sendButton = () => session.host.querySelector<HTMLButtonElement>(".a-comp-send")!
    type(textarea(session.host)!, "第二条")
    for (let i = 0; i < 10_000 && sendButton().disabled; i++) await flush()
    expect(sendButton().disabled).toBe(false)
    sendButton().click()
    for (let i = 0; i < 10_000 && promptAsyncCalls.length === 0; i++) await flush()
    expect(promptAsyncCalls).toHaveLength(1)
    expect(promptAsyncCalls[0]).toMatchObject({
      sessionID: "session-1",
      agent: "codepuppy-readonly",
      parts: [{ type: "text", text: "第二条" }],
    })

    // 等这次发送**落定**再往下走:清空输入框与解锁发送都在 `await promptAsync` 之后,而
    // `promptAsync` 是同步被调用的 —— 不等,下一步敲进去的字会被这次的 setText("") 抹掉,
    // 表现成一个与本判据无关的假红(实测踩过)。
    for (let i = 0; i < 10_000 && textarea(session.host)!.value !== ""; i++) await flush()
    expect(textarea(session.host)!.value).toBe("")

    // ⑤ 解除只读之后,开局的 plan 档仍在,并且这一次它自己上了线。
    permChipOf(session.host)!.click()
    const allowItems = () =>
      [...document.body.querySelectorAll<HTMLButtonElement>('.a-pop-item[role="menuitemradio"]')].filter((item) =>
        item.textContent?.includes(zh["codepuppy.composer.permAllow"]),
      )
    for (let i = 0; i < 10_000 && allowItems().length === 0; i++) await flush()
    allowItems()[0]!.click()
    for (let i = 0; i < 10_000 && permChipOf(session.host)!.getAttribute("data-mode") !== "allow"; i++) await flush()
    expect(permChipOf(session.host)!.getAttribute("data-mode")).toBe("allow")
    expect(planChipOf(session.host)).not.toBeNull()

    type(textarea(session.host)!, "第三条")
    for (let i = 0; i < 10_000 && sendButton().disabled; i++) await flush()
    expect(sendButton().disabled).toBe(false)
    sendButton().click()
    for (let i = 0; i < 10_000 && promptAsyncCalls.length < 2; i++) await flush()
    expect(promptAsyncCalls).toHaveLength(2)
    expect(promptAsyncCalls[1]).toMatchObject({ sessionID: "session-1", agent: "plan" })

    session.dispose()
  })
})

/* ── #894 首页提交后的导航,落在**建这个会话的那个 server** 上 ──────────────────────────
   首页发第一条走 `props.projects.startChat` ⇒ 会话建在**那份 store 连着的 server** 上,而
   过去这里跳的是 legacy `/{目录}/session/{id}` —— 路径里没有任何 server 段,壳只能事后反推
   (`packages/codepuppy-app/src/utils/session-route.ts` 的 `legacySessionServer`:同 id 的 tab,否则回落
   到「完成时的 active server」)。实测(sidecar + 一个 ready 的 WSL,默认 server = 那个 WSL):
   active = `wsl:Ubuntu`,而 store 连的是 `sidecar`,反推恒给 `wsl:Ubuntu`;那台机器上若恰好
   有同 id 会话,打开并污染的就是那个无关会话。

   判据落在**用户可观察的结果**上,而不是某个 memo 的值:
   ① 叶真正交给路由的那个 href,经生产 `parseRoute` 读回来必须是 canonical 的 `session` 路由,
      且 server 段等于建会话的那个 server(锚点是本文件自己的字面量,不 import 生产常量);
   ② 落地页确实是「刚建的那个会话」—— 首页开的开局档位/只读档在它身上接得住(读取走生产的
      `SessionComposerMount`,它自己按 canonical 身份算钥匙)。
   第二条用例把「快照」与「完成时重读」分开:请求在途时 store 改连别的 server,导航仍须落在
   提交那一刻的那个。四个 server key 互不相同,负向夹具不取退化形状;两条用例**提交那一刻**的
   key 也刻意不同(`STORE_SERVER_KEY` / `SUBMIT_TIME_SERVER_KEY`)—— 否则一个把 href 写死成
   `"sidecar"` 的实现两条全绿(R1 审计 Minor)。 */
describe("#894 首页提交后的导航:落地的是真正创建会话的那个 server 上的那个会话", () => {
  test("active server ≠ store 的 server:导航目标带着 store 的 server,落地页就是刚建的那个会话", async () => {
    const projects = projectsApi([project("alpha-code", "/ws/a")])
    await submitFromHomeWithBothOn(projects)

    expect(navigateCalls).toHaveLength(1)
    const landing = parseRoute(navigateCalls[0]!)
    // canonical 的 server 路由,不是 legacy 那条(legacy 的 routeId 是 `legacy-session`,
    // 且它解出来根本没有 server 段 —— 那正是壳只能去猜的原因)。
    expect({ kind: landing.kind, routeId: landing.identity.routeId }).toEqual({
      kind: "session",
      routeId: "session",
    })
    const landed = landing as { serverKey?: string; id?: string }
    expect(landed.id).toBe("session-1")
    expect(landed.serverKey).toBe(STORE_SERVER_KEY)
    expect(landed.serverKey).not.toBe(ACTIVE_SERVER_KEY)

    // 用户可观察:跳过去之后,首页开的开局档位与只读档都在 —— 落地的就是刚建的那个会话。
    const page = mountSessionAt(projects, landed.serverKey!, landed.id!)
    for (let i = 0; i < 10_000 && !textarea(page.host); i++) await flush()
    expect(planChipOf(page.host)).not.toBeNull()
    expect(permChipOf(page.host)!.getAttribute("data-mode")).toBe("readonly")
    page.dispose()
  })

  test("请求在途时 store 改连了别的 server:仍落在**提交那一刻**的那个,不是完成时的", async () => {
    const projects = projectsApi([project("alpha-code", "/ws/a")])
    const [storeServerKey, setStoreServerKey] = createSignal<string | undefined>(SUBMIT_TIME_SERVER_KEY)
    const gate = gateStartChat()

    const home = mountDisposable(() => createComponent(CodePuppyHome, { projects, serverKey: storeServerKey }))
    for (let i = 0; i < 10_000 && !textarea(home.host); i++) await flush()
    type(textarea(home.host)!, "开工")
    await flush()
    textarea(home.host)!.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }))
    for (let i = 0; i < 10_000 && startChatCalls.length === 0; i++) await flush()
    expect(startChatCalls).toHaveLength(1)
    expect(navigateCalls).toEqual([]) // 还在途:会话还没建成,当然还没跳

    // 会话此刻正建在 SUBMIT_TIME_SERVER_KEY 上;这时 store 改连到另一个 server(sidecar 重启换端口 /
    // 用户切了服务器),`props.serverKey()` 从此返回新值。
    await startTransition(() => setStoreServerKey(LATER_SERVER_KEY))
    for (let i = 0; i < 5; i++) await flush()
    gate.release()
    for (let i = 0; i < 10_000 && navigateCalls.length === 0; i++) await flush()

    expect(navigateCalls).toHaveLength(1)
    const landed = parseRoute(navigateCalls[0]!) as { serverKey?: string; id?: string }
    expect(landed.id).toBe("session-1")
    expect(landed.serverKey).toBe(SUBMIT_TIME_SERVER_KEY)
    expect(landed.serverKey).not.toBe(LATER_SERVER_KEY)
    // 与第一条用例提交时的 key 也不同 ⇒ 把 href 写死成任何单个字面量都过不了这两条。
    expect(landed.serverKey).not.toBe(STORE_SERVER_KEY)
    home.dispose()
  })
})

describe("#2018 AC-01 首页 / 新对话首发即上屏:按下发送那一刻刚发出的那条与「思考中」就在屏上", () => {
  const sendButton = (host: HTMLElement) => host.querySelector<HTMLButtonElement>(".a-comp-send")!
  async function typeAndSend(host: HTMLElement, text: string) {
    for (let i = 0; i < 10_000 && !textarea(host); i++) await flush()
    type(textarea(host)!, text)
    for (let i = 0; i < 10_000 && sendButton(host).disabled; i++) await flush()
    expect(sendButton(host).disabled).toBe(false)
    sendButton(host).click()
  }
  const preview = (host: HTMLElement) => host.querySelector("[data-codepuppy-home-sending]")
  const greeting = (host: HTMLElement) => host.querySelector("h1.a-home-greet")

  test("新对话页:click 之后还没建会话,问候语已换成那条与活跃工作过程;晋升进会话页时不闪回问候语", async () => {
    const gate = gateStartChat()
    const page = mountDisposable(() => createComponent(DraftLeaf, { projects: projectsApi([project("alpha-code", "/ws/a")]) }))
    await typeAndSend(page.host, "首发这一句")
    // 同步断言:click 之后一次 await 都没有 —— startChat 还没被调用。
    expect(startChatCalls).toHaveLength(0)
    expect(preview(page.host)?.querySelector(".a-tl-user")?.textContent).toContain("首发这一句")
    expect(preview(page.host)?.querySelector("[data-codepuppy-timeline-row=process]")?.getAttribute("data-active")).toBe("true")
    expect(greeting(page.host)).toBeNull()
    for (let i = 0; i < 10_000 && startChatCalls.length === 0; i++) await flush()
    expect(startChatCalls).toHaveLength(1)
    gate.release()
    for (let i = 0; i < 10_000 && promoteCalls.length === 0; i++) await flush()
    expect(promoteCalls).toHaveLength(1)
    expect(preview(page.host)).not.toBeNull()
    expect(greeting(page.host)).toBeNull()
    page.dispose()
  })

  test("首页:首发没被受理 ⇒ 那条撤回、问候语回来、草稿留在输入框;原样再发用同一个 messageID 并跳进会话", async () => {
    const base = projectsApi([project("alpha-code", "/ws/a")])
    let refuse = true
    const api: CodePuppyProjectsApi = {
      ...base,
      startChat: async (...args: Parameters<CodePuppyProjectsApi["startChat"]>) => {
        const result = await base.startChat(...args)
        return refuse ? { kind: "definite" as const, error: "selection-failed" as const } : result
      },
    }
    const gate = gateStartChat()
    const home = mountDisposable(() => createComponent(CodePuppyHome, { projects: api, serverKey: () => STORE_SERVER_KEY }))
    await typeAndSend(home.host, "会失败的首发")
    expect(preview(home.host)?.querySelector(".a-tl-user")?.textContent).toContain("会失败的首发")
    expect(greeting(home.host)).toBeNull()
    for (let i = 0; i < 10_000 && startChatCalls.length === 0; i++) await flush()
    gate.release()
    for (let i = 0; i < 10_000 && preview(home.host); i++) await flush()
    expect(preview(home.host)).toBeNull()
    expect(greeting(home.host)).not.toBeNull()
    expect(textarea(home.host)!.value).toBe("会失败的首发")
    expect(navigateCalls).toEqual([])

    startChatGate = undefined
    refuse = false
    for (let i = 0; i < 10_000 && sendButton(home.host).disabled; i++) await flush()
    sendButton(home.host).click()
    expect(preview(home.host)?.querySelector(".a-tl-user")?.textContent).toContain("会失败的首发")
    for (let i = 0; i < 10_000 && navigateCalls.length === 0; i++) await flush()
    expect(navigateCalls).toHaveLength(1)
    expect(startChatOptions).toHaveLength(2)
    expect(startChatOptions[1]!.messageID).toBe(startChatOptions[0]!.messageID)
    home.dispose()
  })
})

// SPEC-desktop-execution-feedback AC-05(DESIGN §4.3):首页与新对话页,按钮与回车同一条提交。首发记录由草稿所有者持有:
// 回执丢了先按原会话、原 messageID 只读核实,读到就进会话(不再 POST),读不到是「待核实」而不是发送失败;输入框重挂后原文与附件
// 原样回来(不用重打),再发仍是原来那一次;明确未受理走既有可编辑恢复;旧回执晚到不拿走等待期间新写的内容。
describe("AC-05 首发暂不确定、在途重挂与旧回执晚到:仍是原来那一次提交", () => {
  const sendButton = (host: HTMLElement) => host.querySelector<HTMLButtonElement>(".a-comp-send")!
  const notice = (host: HTMLElement) => host.querySelector<HTMLElement>("[data-codepuppy-launch]")
  const toastText = () => Array.from(document.querySelectorAll(".a-toast")).map((toast) => toast.textContent ?? "").join("\n")
  /** 提示是窗口级的(前面用例推的还开着):挂上提示区后先全部关掉,只看本条用例推的。 */
  async function freshToasts() {
    mount(() => createComponent(ToastViewport, {}) as HTMLElement)
    await flush()
    document.querySelectorAll<HTMLButtonElement>(".a-toast-x").forEach((button) => button.click())
    await flush()
    expect(document.querySelectorAll(".a-toast")).toHaveLength(0)
  }
  async function typeIn(host: HTMLElement, text: string) {
    for (let i = 0; i < 10_000 && !textarea(host); i++) await flush()
    type(textarea(host)!, text)
    for (let i = 0; i < 10_000 && sendButton(host).disabled; i++) await flush()
    expect(sendButton(host).disabled).toBe(false)
  }
  async function until(check: () => boolean) {
    for (let i = 0; i < 10_000 && !check(); i++) await flush()
    expect(check()).toBe(true)
  }
  function send(host: HTMLElement, by: "button" | "enter") {
    if (by === "button") return sendButton(host).click()
    textarea(host)!.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }))
  }
  /** 第 `n` 次 startChat 的结局:ambiguous = 回执丢了;definite = 明确未受理;其余照常受理(会话 `session-1`)。 */
  const outcomes = (base: CodePuppyProjectsApi, plan: Array<"ambiguous" | "definite" | "ok">, landedOnAmbiguous = false) => {
    let calls = 0
    return {
      ...base,
      startChat: async (...args: Parameters<CodePuppyProjectsApi["startChat"]>) => {
        const result = await base.startChat(...args)
        const outcome = plan[calls++] ?? "ok"
        if (outcome === "ambiguous") {
          if (landedOnAmbiguous) landedMessages.add(args[3].messageID)
          return { kind: "ambiguous" as const, cause: "transport" as const }
        }
        if (outcome === "definite") return { kind: "definite" as const, error: "selection-failed" as const }
        return result
      },
    } satisfies CodePuppyProjectsApi
  }
  const mountEntry = (entry: "home" | "draft", api: CodePuppyProjectsApi, draftId: string) =>
    entry === "home"
      ? mountDisposable(() => createComponent(CodePuppyHome, { projects: api, serverKey: () => STORE_SERVER_KEY }))
      : mountDisposable(() => createComponent(DraftLeaf, { projects: api, draftId }))
  const handedOff = () => navigateCalls.length + promoteCalls.length
  const entryName = (entry: "home" | "draft") => (entry === "home" ? "首页" : "新对话页")

  // 变异验证:把首发关联放回组件本地 ⇒ 重挂后再发换了会话 id 与 messageID;去掉记录代管的草稿 ⇒ 首页重挂后原文没了;
  // 去掉重新进来与再按发送前的只读核实 ⇒ landedReads 少两次。
  for (const entry of ["home", "draft"] as const) {
    for (const by of ["button", "enter"] as const) {
      test(`${entryName(entry)} × ${by === "button" ? "按钮" : "回车"}:回执丢了且读不到 ⇒ 待核实;重挂后原文仍在,先核实再发,仍是原来那一次`, async () => {
        await freshToasts()
        const api = outcomes(projectsApi([project("alpha-code", "/ws/a")]), ["ambiguous"])
        const first = mountEntry(entry, api, `draft-ac05-${by}`)
        await typeIn(first.host, "暂不确定的首发")
        send(first.host, by)
        await until(() => notice(first.host)?.dataset.codepuppyLaunch === "unconfirmed")
        expect(notice(first.host)!.textContent).toBe(zh["codepuppy.composer.launchUnconfirmed"])
        expect(toastText()).not.toContain(zh["codepuppy.composer.sendFailed"])
        expect(landedReads).toEqual([startChatOptions[0]!.messageID])
        expect(textarea(first.host)!.value).toBe("暂不确定的首发")
        expect(handedOff()).toBe(0)
        first.dispose()

        const again = mountEntry(entry, api, `draft-ac05-${by}`)
        for (let i = 0; i < 10_000 && !textarea(again.host); i++) await flush()
        // 不补输:重挂后的原文就是草稿所有者交回来的那一份。
        expect(textarea(again.host)!.value).toBe("暂不确定的首发")
        // 重新进来先只读核实一次,仍读不到 ⇒ 仍待核实,不重发。
        await until(() => landedReads.length === 2 && notice(again.host)?.dataset.codepuppyLaunch === "unconfirmed")
        expect(startChatOptions).toHaveLength(1)
        for (let i = 0; i < 10_000 && sendButton(again.host).disabled; i++) await flush()
        send(again.host, by)
        await until(() => startChatOptions.length === 2)
        expect(landedReads).toHaveLength(3)
        const [one, two] = startChatOptions as [NonNullable<(typeof startChatOptions)[number]>, NonNullable<(typeof startChatOptions)[number]>]
        expect(one.sessionID?.startsWith("ses_")).toBe(true)
        expect(two.sessionID).toBe(one.sessionID)
        expect(two.messageID).toBe(one.messageID)
        expect(two.existingSessionID).toBeUndefined()
        expect(startChatCalls.map((call) => call.body)).toEqual(["暂不确定的首发", "暂不确定的首发"])
        await until(() => handedOff() === 1)
        // 交接那一刻新会话的目录已经记给窗口:会话页一挂上就有目录,不先把工作区置空再重挂。
        expect(handoffDirectories).toEqual([startChatCalls[1]!.directory])
        expect(handoffDirectories[0]).toBeTruthy()
        again.dispose()
      })
    }
  }

  // 变异验证:去掉回执丢失后的只读核实 ⇒ 停在待核实、不进会话;核实读到后仍走 startChat ⇒ startChatCalls 变 2。
  for (const entry of ["home", "draft"] as const) {
    test(`${entryName(entry)}:回执丢了但消息已落成 ⇒ 只读核实读到即进入原会话,没有第二次发送`, async () => {
      const api = outcomes(projectsApi([project("alpha-code", "/ws/a")]), ["ambiguous"], true)
      const page = mountEntry(entry, api, "draft-ac05-landed")
      await typeIn(page.host, "已落成的首发")
      send(page.host, "button")
      await until(() => handedOff() === 1)
      expect(startChatCalls).toHaveLength(1)
      expect(landedReads).toEqual([startChatOptions[0]!.messageID])
      const sessionID = startChatOptions[0]!.sessionID!
      if (entry === "home") expect(parseRoute(navigateCalls[0]!)).toMatchObject({ kind: "session", id: sessionID })
      else expect(promoteCalls[0]!.sessionId).toBe(sessionID)
      page.dispose()
    })
  }

  test("新对话页:待核实后重新进来,只读核实这次读到了 ⇒ 直接进入原会话,不再发送", async () => {
    const api = outcomes(projectsApi([project("alpha-code", "/ws/a")]), ["ambiguous"])
    const first = mountEntry("draft", api, "draft-ac05-reentry")
    await typeIn(first.host, "迟到落成的首发")
    send(first.host, "enter")
    await until(() => notice(first.host)?.dataset.codepuppyLaunch === "unconfirmed")
    first.dispose()
    landedMessages.add(startChatOptions[0]!.messageID)
    const again = mountEntry("draft", api, "draft-ac05-reentry")
    await until(() => promoteCalls.length === 1)
    expect(promoteCalls[0]!.sessionId).toBe(startChatOptions[0]!.sessionID!)
    expect(startChatCalls).toHaveLength(1)
    again.dispose()
  })

  // 变异验证:卸载时不由草稿所有者代管 ⇒ 重挂后原文与附件都没了;重挂实例不看首发记录 ⇒ 在途时发送按钮可按(会再发一次)。
  for (const entry of ["home", "draft"] as const) {
    test(`${entryName(entry)}:首发在途切走再回来,原文${entry === "draft" ? "与附件" : ""}仍在、暂不能再发;明确未受理后可直接重试,仍是原提交`, async () => {
      await freshToasts()
      const draftId = "draft-ac05-inflight"
      setLiveDrafts([draftId])
      if (entry === "draft") newSessionDraftStash.capture(draftId, { text: "", mentions: [], attachments: [attachment("att-1", "one.png")], pendingReads: [] })
      const gate = gateStartChat()
      const api = outcomes(projectsApi([project("alpha-code", "/ws/a")]), ["definite"])
      const first = mountEntry(entry, api, draftId)
      await typeIn(first.host, "在途切走的首发")
      if (entry === "draft") expect(attachmentNames(first.host)).toEqual(["one.png"])
      send(first.host, "button")
      await until(() => startChatCalls.length === 1)
      first.dispose()

      const again = mountEntry(entry, api, draftId)
      for (let i = 0; i < 10_000 && !textarea(again.host); i++) await flush()
      expect(textarea(again.host)!.value).toBe("在途切走的首发")
      if (entry === "draft") expect(attachmentNames(again.host)).toEqual(["one.png"])
      // 模型链就绪之后仍不能再发(按钮与回车都不行):原来那一次还在路上。
      for (let i = 0; i < 40; i++) await flush()
      expect(sendButton(again.host).disabled).toBe(true)
      send(again.host, "enter")
      for (let i = 0; i < 10; i++) await flush()
      expect(startChatCalls).toHaveLength(1)
      gate.release()
      await until(() => !sendButton(again.host).disabled)
      expect(textarea(again.host)!.value).toBe("在途切走的首发")
      if (entry === "draft") expect(attachmentNames(again.host)).toEqual(["one.png"])
      expect(toastText()).toContain(zh["codepuppy.composer.sendFailed"])
      expect(handedOff()).toBe(0)
      startChatGate = undefined
      send(again.host, "button")
      await until(() => handedOff() === 1)
      expect(startChatOptions).toHaveLength(2)
      expect(startChatOptions[1]!.messageID).toBe(startChatOptions[0]!.messageID)
      again.dispose()
    })
  }

  // 变异验证:卸载时只在首发记录已存在才代管草稿 ⇒ 审核还在途时切走,被拒后回来原文与附件都没了。
  for (const entry of ["home", "draft"] as const) {
    test(`${entryName(entry)}:首发在本机内容审核时切走、随后审核拦下 ⇒ 回来原文${entry === "draft" ? "与附件" : ""}仍在,没有发出去`, async () => {
      const draftId = "draft-ac05-moderation"
      setLiveDrafts([draftId])
      if (entry === "draft") newSessionDraftStash.capture(draftId, { text: "", mentions: [], attachments: [attachment("att-1", "one.png")], pendingReads: [] })
      const checking = Promise.withResolvers<boolean>()
      const checked: string[] = []
      window.api.moderation.check = (body: string) => (checked.push(body), checking.promise)
      const api = projectsApi([project("alpha-code", "/ws/a")])
      const first = mountEntry(entry, api, draftId)
      await typeIn(first.host, "审核途中切走的首发")
      if (entry === "draft") expect(attachmentNames(first.host)).toEqual(["one.png"])
      send(first.host, "button")
      await until(() => checked.length === 1)
      first.dispose()

      const again = mountEntry(entry, api, draftId)
      for (let i = 0; i < 10_000 && !textarea(again.host); i++) await flush()
      expect(textarea(again.host)!.value).toBe("审核途中切走的首发")
      if (entry === "draft") expect(attachmentNames(again.host)).toEqual(["one.png"])
      // 审核还没回来:原来那一次仍在路上,重挂的输入框不能再发一次。
      for (let i = 0; i < 40; i++) await flush()
      expect(sendButton(again.host).disabled).toBe(true)
      checking.resolve(true)
      await until(() => !sendButton(again.host).disabled)
      expect(textarea(again.host)!.value).toBe("审核途中切走的首发")
      if (entry === "draft") expect(attachmentNames(again.host)).toEqual(["one.png"])
      expect(startChatCalls).toHaveLength(0)
      expect(handedOff()).toBe(0)
      again.dispose()
    })
  }

  // 变异验证:受理后无条件清空输入框 ⇒ 等待期间新写的那句被清掉,新会话的草稿暂存里也没有它。
  for (const entry of ["home", "draft"] as const) {
    for (const remount of [false, true]) {
      test(`${entryName(entry)}:首发在途时${remount ? "切走回来" : ""}接着写的新内容,旧回执受理后不被清掉,随交接带进新会话`, async () => {
        const gate = gateStartChat()
        const api = projectsApi([project("alpha-code", "/ws/a")])
        let page = mountEntry(entry, api, "draft-ac05-late")
        await typeIn(page.host, "第一句")
        send(page.host, "button")
        await until(() => startChatCalls.length === 1)
        if (remount) {
          page.dispose()
          page = mountEntry(entry, api, "draft-ac05-late")
          for (let i = 0; i < 10_000 && !textarea(page.host); i++) await flush()
          expect(textarea(page.host)!.value).toBe("第一句")
        }
        type(textarea(page.host)!, "等待时写的第二句")
        await flush()
        gate.release()
        await until(() => handedOff() === 1)
        const key = identityKey({ serverKey: STORE_SERVER_KEY, directory: startChatCalls[0]!.directory, sessionID: "session-1" })
        expect(sessionDraftStash.restore(key)?.text).toBe("等待时写的第二句")
        page.dispose()
      })
    }
  }
})

/* ── #925 审计 Major:draft 的生产者不止 codepuppy-sidebar 一个 ────────────────────────────
   上游 Titlebar 的「+ 新标签」/ mod+t(packages/codepuppy-app/src/components/titlebar.tsx `openNewTab`,
   五个分支)建的 draft 带的是 active(或兜底)server;而新对话页发第一条恒经
   `props.projects.startChat` 把会话建在 projects store 连着的 server 上。收口在唯一消费者:
   CodePuppyNewSession 挂载/取到 key 后把不同值的 draft.server 钉回 projects key,上游 `promoteDraft`
   按 `draft.server` 建的 session tab 与导航才落在真正持有会话的那台。
   判据纪律:两组用例的 projects key 用**不同**字面量(STORE / LATER),写死单值的实现两条同时
   过不了;负向夹具的 draft.server 也取两个互不相同的非退化值(ACTIVE / SUBMIT_TIME)。 */
describe("#925 上游入口建的 draft(带 active server)在唯一消费者处被钉回 projects key", () => {
  test("draft 带 active server ⇒ server 段被钉回,晋升读到的就是 projects key;收口重挂不吞已有内容", async () => {
    // 用户此前在这条 draft 里输入过(经暂存注入 —— 与切目录内容保护同一条路)。
    newSessionDraftStash.capture("draft-1", { text: "上游入口建的草稿", mentions: [], attachments: [], pendingReads: [] })
    setDraft({ server: ACTIVE_SERVER_KEY, directory: "/ws/a" })
    const host = mount(() => createComponent(DraftLeaf, { projects: projectsApi([project("alpha-code", "/ws/a")]) }))
    for (let i = 0; i < 10_000 && draft().server !== STORE_SERVER_KEY; i++) await flush()

    expect(updateDraftCalls).toEqual([{ draftID: "draft-1", patch: { server: STORE_SERVER_KEY } }])
    expect(draft().server).toBe(STORE_SERVER_KEY)
    // 收口引发的重挂不吞内容(卸载捕获 → 重挂取回,与切目录同一条暂存路)。
    for (let i = 0; i < 10_000 && !textarea(host)?.value; i++) await flush()
    expect(textarea(host)!.value).toBe("上游入口建的草稿")

    // 用户可观察的终点:晋升(上游按 draft.server 建 tab + 导航)读到的 server 是 projects key,
    // 不是建 draft 那一刻的 active server —— 打开的才是真正持有这个会话的机器。
    textarea(host)!.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }))
    for (let i = 0; i < 10_000 && promoteCalls.length === 0; i++) await flush()
    expect(startChatCalls).toHaveLength(1)
    expect(promoteCalls).toEqual([{ server: STORE_SERVER_KEY, sessionId: "session-1" }])
  })

  test("钉回的是**这份 projects 连着的那个** key,不是任何单一字面量(第二组 key 全不同)", async () => {
    setDraft({ server: SUBMIT_TIME_SERVER_KEY, directory: "/ws/a" })
    mount(() =>
      createComponent(DraftLeaf, {
        projects: projectsApi([project("alpha-code", "/ws/a")]),
        serverKey: () => LATER_SERVER_KEY,
      }),
    )
    for (let i = 0; i < 10_000 && draft().server !== LATER_SERVER_KEY; i++) await flush()
    expect(updateDraftCalls).toEqual([{ draftID: "draft-1", patch: { server: LATER_SERVER_KEY } }])
    expect(draft().server).toBe(LATER_SERVER_KEY)
  })

  test("draft.server 已等于 projects key ⇒ 零写入、零重挂(收口是条件的,不是每次挂载都拍一下)", async () => {
    const host = mount(() => createComponent(DraftLeaf, { projects: projectsApi([project("alpha-code", "/ws/a")]) }))
    const before = textarea(host)!
    for (let i = 0; i < 5; i++) await flush()
    expect(updateDraftCalls).toEqual([])
    expect(draft().server).toBe(STORE_SERVER_KEY)
    expect(textarea(host)).toBe(before) // 没重挂
  })

  test("挂载时 key 还没就绪(sidecar 迟启动)⇒ 不猜不写;就绪那一刻补钉", async () => {
    setDraft({ server: ACTIVE_SERVER_KEY, directory: "/ws/a" })
    const [lateKey, setLateKey] = createSignal<string | undefined>(undefined)
    mount(() =>
      createComponent(DraftLeaf, {
        projects: projectsApi([project("alpha-code", "/ws/a")]),
        serverKey: lateKey,
      }),
    )
    for (let i = 0; i < 5; i++) await flush()
    expect(updateDraftCalls).toEqual([]) // key 缺席:不写 undefined,也不拿 active 兜底
    expect(draft().server).toBe(ACTIVE_SERVER_KEY)

    setLateKey(STORE_SERVER_KEY)
    for (let i = 0; i < 10_000 && draft().server !== STORE_SERVER_KEY; i++) await flush()
    expect(updateDraftCalls).toEqual([{ draftID: "draft-1", patch: { server: STORE_SERVER_KEY } }])
    expect(draft().server).toBe(STORE_SERVER_KEY)
  })
})

/* ── #2024 首条消息受理后草稿晋升为会话:收口 effect 不得把已移除的草稿当成 server 不同 ──────
   生产 `index.tsx` 的 `promoteDraft` 先 `tabs.promoteDraft`(草稿原位换成会话页签)再导航。晋升让
   `tabs.draft(draftId)` 变成 undefined;收口 effect 若把它读成「server 不同」就去 `updateDraft` 一条
   已不存在的草稿 —— 生产 `updateDraft` 照样写回一份新数组,effect 读到又跑,导航永远到不了。
   这里用**生产** `createTabsState`(内存存储,不是替身)与和 `index.tsx` 同序的晋升回调。 */
describe("#2024 草稿晋升为会话后不回写已移除的草稿", () => {
  function memoryStorage() {
    const writes: string[] = []
    return {
      writes,
      storage: { getItem: async () => null, setItem: async (_key: string, value: string) => void writes.push(value), removeItem: async () => {} },
    }
  }

  test("首条发出 ⇒ 页签原位换成会话、导航落到会话页,草稿不再被写回", async () => {
    const memory = memoryStorage()
    realTabs = tabsStore.createTabsState(memory.storage, () => "draft-real")
    await flush()
    realTabs.newDraft({ server: STORE_SERVER_KEY, directory: "/ws/a" })
    const navigated: string[] = []
    const host = mount(() =>
      createComponent(CodePuppyNewSession, {
        projects: projectsApi([project("alpha-code", "/ws/a")]),
        serverKey: () => STORE_SERVER_KEY,
        draftId: "draft-real",
        // 与 index.tsx 同序:先晋升页签,再导航。
        promoteDraft: (session: { sessionId: string }) => {
          realTabs!.promoteDraft("draft-real", { server: STORE_SERVER_KEY, sessionId: session.sessionId })
          navigated.push(`${STORE_SERVER_KEY}/${session.sessionId}`)
        },
      }),
    )
    for (let i = 0; i < 10_000 && !textarea(host); i++) await flush()
    const writesBefore = memory.writes.length
    type(textarea(host)!, "第一条")
    await flush()
    textarea(host)!.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }))
    for (let i = 0; i < 10_000 && navigated.length === 0; i++) await flush()

    expect(startChatCalls).toHaveLength(1)
    expect(navigated).toEqual([`${STORE_SERVER_KEY}/session-1`])
    expect(realTabs.all()).toEqual([{ type: "session", server: STORE_SERVER_KEY, sessionId: "session-1", directory: "/ws/a" }])
    expect(realTabs.draft("draft-real")).toBeUndefined()
    // 晋升只写一次;已移除的草稿不再触发任何写回。
    for (let i = 0; i < 5; i++) await flush()
    expect(memory.writes.length - writesBefore).toBe(1)
  })

  test("key 迟到仍钉回尚存的草稿;草稿移除后 key 再变,不再写回", async () => {
    const memory = memoryStorage()
    realTabs = tabsStore.createTabsState(memory.storage, () => "draft-real")
    await flush()
    realTabs.newDraft({ server: ACTIVE_SERVER_KEY, directory: "/ws/a" })
    const [lateKey, setLateKey] = createSignal<string | undefined>(undefined)
    mount(() =>
      createComponent(CodePuppyNewSession, {
        projects: projectsApi([project("alpha-code", "/ws/a")]),
        serverKey: lateKey,
        draftId: "draft-real",
        promoteDraft: () => {},
      }),
    )
    for (let i = 0; i < 5; i++) await flush()
    expect(realTabs.draft("draft-real")?.server).toBe(ACTIVE_SERVER_KEY)

    setLateKey(STORE_SERVER_KEY)
    for (let i = 0; i < 10_000 && realTabs.draft("draft-real")?.server !== STORE_SERVER_KEY; i++) await flush()
    expect(realTabs.draft("draft-real")?.server).toBe(STORE_SERVER_KEY)

    realTabs.promoteDraft("draft-real", { server: STORE_SERVER_KEY, sessionId: "session-1" })
    const after = realTabs.all()
    const writes = memory.writes.length
    setLateKey(LATER_SERVER_KEY)
    for (let i = 0; i < 5; i++) await flush()
    expect(realTabs.all()).toBe(after)
    expect(memory.writes.length).toBe(writes)
  })
})

/* ── #582(PR#954 审计 Major-2)斜杠 source 的生产接线 ─────────────────────────────────
   本票唯一的取数点是两跳:composer 在发送当下读引擎 `/command` 声明的 source
   (codepuppy-composer.tsx 的 `slashSourceOf(matched)` + capture 展开),真 dock 的
   `onSlashCommand` 再把 `capture.source` 透传进 `recordSessionSlashOrigin`
   (session-composer-dock.tsx)。此前三层判据全部从「已带 source 的登记」开始注入 ——
   删掉任一跳,生产上 source 永远到不了 chip、技能/MCP 命令全退回通用灰,而闸门全绿。
   这里挂**生产 SessionComposerDock**(内含生产 SessionComposerMount 与 CodePuppyComposer),
   从输入框真发斜杠,断言 registry 的读口 —— 一条判据同时穿过两跳。
   (codepuppy-composer-model.cases.ts 的原则同样适用:用测试自建复刻一份 dock 绑定不算证据。) */
describe("#582 斜杠 source 生产接线:composer 发送 → 真 dock 捕获 → 登记", () => {
  const SLASH_IDENTITY = { serverKey: STORE_SERVER_KEY, directory: DEFAULT_WORKSPACE, sessionID: "session-9" }

  function mountRealDock(projects: CodePuppyProjectsApi, activity: "idle" | "running" = "idle") {
    return mountDisposable(() =>
      createComponent(SessionComposerDock, {
        live: {
          current: () => ({ identity: SLASH_IDENTITY, project: "alpha-code", title: "会话", activity }),
          accepts: (candidate: typeof SLASH_IDENTITY) =>
            candidate.serverKey === SLASH_IDENTITY.serverKey &&
            candidate.directory === SLASH_IDENTITY.directory &&
            candidate.sessionID === SLASH_IDENTITY.sessionID,
        },
        projects,
      } as never),
    )
  }

  async function sendSlash(host: HTMLElement, body: string) {
    const sendButton = () => host.querySelector<HTMLButtonElement>(".a-comp-send")!
    const before = sessionCommandCalls.length
    type(textarea(host)!, body)
    for (let i = 0; i < 10_000 && sendButton().disabled; i++) await flush()
    expect(sendButton().disabled).toBe(false)
    sendButton().click()
    for (let i = 0; i < 10_000 && sessionCommandCalls.length === before; i++) await flush()
    // 发送落定(setText("") 在 await 之后)再返回,下一次输入才不会被这次的清空抹掉(#888 实测)。
    for (let i = 0; i < 10_000 && textarea(host)!.value !== ""; i++) await flush()
  }

  test("#1643 AC1/AC2 真 dock 消费当前会话消息:首屏历史在途(还没有消息表)不发,读回后才按请求审批发送", async () => {
    // 2.x 同步 store 的首屏读取不置 history.loading,在途就是「这一会话还没有消息表」(engine-sync syncSession)。
    setDockMessages(undefined)
    const dock = mountRealDock(projectsApi([project("alpha-code", "/ws/a")]))
    type(textarea(dock.host)!, "继续")
    for (let i = 0; i < 20; i++) await flush()
    expect(dock.host.querySelector<HTMLButtonElement>(".a-comp-send")!.disabled).toBe(true)
    textarea(dock.host)!.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }))
    expect(promptAsyncCalls).toHaveLength(0)
    setDockMessages([{ role: "user", agent: "codepuppy-ask" }])
    for (let i = 0; i < 20; i++) await flush()
    expect(dock.host.querySelector(".a-chip-perm")!.getAttribute("data-mode")).toBe("ask")
    dock.host.querySelector<HTMLButtonElement>(".a-comp-send")!.click()
    for (let i = 0; i < 10_000 && promptAsyncCalls.length === 0; i++) await flush()
    expect(promptAsyncCalls[0]).toMatchObject({ sessionID: "session-9", agent: "codepuppy-ask" })
  })

  test("#1652 audit: stop on a running turn records the raw serverSync turn", async () => {
    // Same user/assistant identity envelope used by the stop-button regression; the dock reads the sync table as-is.
    setDockMessages([{ role: "user", agent: "codepuppy-ask", id: "msg_stop_loading" },
      { role: "assistant", agent: "codepuppy-ask", id: "msg_stop_assistant", parentID: "msg_stop_loading", time: { created: 1000 } }])
    abortRecorded = false
    const dock = mountRealDock(projectsApi([project("alpha-code", "/ws/a")]), "running")
    const stop = dock.host.querySelector<HTMLButtonElement>(".a-comp-stop")!
    expect(stop.disabled).toBe(false)
    stop.click()
    for (let i = 0; i < 10_000 && !abortRecorded; i++) await flush()
    expect(abortRecorded).toBe(true)
  })

  test("#1657 AC1 首次历史到达和同步刷新不覆盖显式选择,发送与 chip 同值", async () => {
    setDockMessages(undefined)
    const dock = mountRealDock(projectsApi([project("alpha-code", "/ws/a")]))
    await flush()
    await pickPerm(dock.host, "ask")
    // role/agent projection of msg_1aeb9bfed0013zyS7q3wjvERoR in the #1657 transcript.
    setDockMessages([{ role: "user", agent: "build" }])
    await flush()
    expect(permChipOf(dock.host)!.getAttribute("data-mode")).toBe("ask")
    setDockMessages([{ role: "user", agent: "build" }])
    window.dispatchEvent(new Event("blur"))
    window.dispatchEvent(new Event("focus"))
    document.dispatchEvent(new Event("visibilitychange"))
    await flush()
    expect(permChipOf(dock.host)!.getAttribute("data-mode")).toBe("ask")
    type(textarea(dock.host)!, "继续")
    const button = () => dock.host.querySelector<HTMLButtonElement>(".a-comp-send")!
    for (let i = 0; i < 10_000 && button().disabled; i++) await flush()
    expect(button().disabled).toBe(false)
    button().click()
    for (let i = 0; i < 10_000 && promptAsyncCalls.length === 0; i++) await flush()
    expect(promptAsyncCalls[0]).toMatchObject({ agent: "codepuppy-ask" })
    await pickPerm(dock.host, "allow")
    setDockMessages([{ role: "user", agent: "codepuppy-ask" }])
    await flush()
    expect(permChipOf(dock.host)!.getAttribute("data-mode")).toBe("allow")
  })

  test("#1643 AC3 长对话加载更早消息时发送不被禁用,仍按当前请求审批发送", async () => {
    // engine-sync loadOlder keeps the session's message table in place while the older page is in flight;
    // the dock reads only that table, so a long conversation loading older pages stays sendable.
    setDockMessages([{ role: "user", agent: "codepuppy-ask" }])
    const dock = mountRealDock(projectsApi([project("alpha-code", "/ws/a")]))
    type(textarea(dock.host)!, "加载历史时继续")
    for (let i = 0; i < 20; i++) await flush()
    const button = dock.host.querySelector<HTMLButtonElement>(".a-comp-send")!
    expect(button.disabled).toBe(false)
    button.click()
    for (let i = 0; i < 10_000 && promptAsyncCalls.length === 0; i++) await flush()
    expect(promptAsyncCalls[0]).toMatchObject({ sessionID: "session-9", agent: "codepuppy-ask" })
  })

  test("command.list 声明 skill/mcp → 登记逐条带对应 source(两个不同字面量,写死单值满足不了)", async () => {
    commandListEntries = [
      { name: "helios-brief", description: "周报", source: "skill" },
      { name: "atlas9:pull-issues", description: "拉取 issue", source: "mcp" },
    ]
    const dock = mountRealDock(projectsApi([project("alpha-code", "/ws/a")]))
    for (let i = 0; i < 10_000 && !textarea(dock.host); i++) await flush()

    await sendSlash(dock.host, "/helios-brief 本周")
    expect(sessionCommandCalls).toHaveLength(1)
    expect(sessionCommandCalls[0]).toMatchObject({ command: "helios-brief", arguments: "本周", sessionID: "session-9" })
    let origins = sessionSlashOriginsFor(SLASH_IDENTITY)
    expect(origins).toHaveLength(1)
    expect(origins[0]).toMatchObject({ command: "helios-brief", source: "skill", assistantMessageID: "msg_slash_1" })

    await sendSlash(dock.host, "/atlas9:pull-issues")
    origins = sessionSlashOriginsFor(SLASH_IDENTITY)
    expect(origins).toHaveLength(2)
    expect(origins[1]).toMatchObject({ command: "atlas9:pull-issues", source: "mcp" })
    // 斜杠命中注册表的发送只走引擎命令通道 —— 登记不可能来自别的路径。
    expect(promptAsyncCalls).toHaveLength(0)
    dock.dispose()
  })

  test("声明缺席或非法 → 登记不带 source 键(fail-closed;名字里有 skill 也不反推)", async () => {
    commandListEntries = [{ name: "triage-board" }, { name: "skill-sync", source: "wizard" }]
    const dock = mountRealDock(projectsApi([project("alpha-code", "/ws/a")]))
    for (let i = 0; i < 10_000 && !textarea(dock.host); i++) await flush()

    await sendSlash(dock.host, "/triage-board")
    await sendSlash(dock.host, "/skill-sync now")
    const origins = sessionSlashOriginsFor(SLASH_IDENTITY)
    expect(origins).toHaveLength(2)
    expect(Object.hasOwn(origins[0]!, "source")).toBe(false)
    expect(Object.hasOwn(origins[1]!, "source")).toBe(false)
    dock.dispose()
  })
})

/* ── [ac#1225] AC1:会话页 composer 正下方的 AI 生成内容标识 ────────────────────────────
   《人工智能生成合成内容标识办法》要求生成结果面带显式标识。这类文案的典型死法不是写错,
   是**下一次改 UI 时被顺手删掉而没人知道** —— 它没有任何行为依赖它,删掉之后所有别的用例照绿。
   所以判据挂在**真 DOM** 上,而不是挂在字典里:挂真 dock(生产 SessionComposerDock,内含生产
   SessionComposerMount 与 CodePuppyComposer),看渲染出来的节点在哪、写着什么。
   期望值是**测试里的字面量**(owner 2026-09-09 逐字给定的那句),不是从字典读回来的 ——
   期望值与被测对象同源的话,把字典改成任意别的话它照样绿。
   本节**不**覆盖 AC2(全部生成结果呈现面 + 单一权威清单)与 AC3(复制/导出不丢标识):
   `#1225` 因此保持 open。 */
describe("#1225 AI 生成内容标识:会话页输入框下方一行小字", () => {
  const IDENTITY = { serverKey: STORE_SERVER_KEY, directory: DEFAULT_WORKSPACE, sessionID: "session-1225" }

  function mountDock() {
    return mountDisposable(() =>
      createComponent(SessionComposerDock, {
        live: {
          current: () => ({ identity: IDENTITY, project: "alpha-code", title: "会话", activity: "idle" }),
          accepts: (candidate: typeof IDENTITY) =>
            candidate.serverKey === IDENTITY.serverKey &&
            candidate.directory === IDENTITY.directory &&
            candidate.sessionID === IDENTITY.sessionID,
        },
        projects: projectsApi([project("alpha-code", "/ws/a")]),
      } as never),
    )
  }

  async function mountedDock() {
    const mounted = mountDock()
    for (let i = 0; i < 10_000 && !textarea(mounted.host); i++) await flush()
    expect(textarea(mounted.host), "composer 没挂起来 —— 本次测量作废,不是标识不见了").toBeTruthy()
    return mounted
  }

  test("标识就在 composer 下方,恰好一处,文案与 owner 给定的逐字相同", async () => {
    const mounted = await mountedDock()
    try {
      const dockRoot = mounted.host.querySelector("[data-codepuppy-session-dock]")!
      expect(dockRoot).toBeTruthy()

      const lines = dockRoot.querySelectorAll("[data-codepuppy-ai-disclaimer]")
      expect(lines).toHaveLength(1)
      expect(lines[0]!.textContent?.trim()).toBe("内容由AI生成,仅供参考")

      // 「下方」是可观察的 DOM 次序,不是散文:标识是 dock 的直接子节点,排在 composer(现在连同它下面的托盘
      // 一起装在 `.a-comp-wrap` 里,界面优化 BR-04)之后。
      const kids = Array.from(dockRoot.children)
      const composerIndex = kids.findIndex(
        (el) => el.hasAttribute("data-codepuppy-composer") || el.querySelector(":scope > [data-codepuppy-composer]"),
      )
      const disclaimerIndex = kids.findIndex((el) => el.hasAttribute("data-codepuppy-ai-disclaimer"))
      expect(composerIndex).toBeGreaterThanOrEqual(0)
      expect(disclaimerIndex).toBeGreaterThan(composerIndex)
      // 它是 dock 的最后一件东西 —— 有人把别的卡片塞到 composer 与标识之间时也要红。
      expect(disclaimerIndex).toBe(kids.length - 1)
    } finally {
      mounted.dispose()
    }
  })

  test("同一个生产节点在 en 下给出等义英文,而不是回落成中文或裸 key", async () => {
    const mounted = await mountedDock()
    try {
      const line = mounted.host.querySelector("[data-codepuppy-ai-disclaimer]")!
      expect(line.textContent?.trim()).toBe("内容由AI生成,仅供参考")

      setLocale("en")
      await flush()
      expect(line.textContent?.trim()).toBe("AI-generated content — double-check anything important.")
    } finally {
      setLocale("zh")
      mounted.dispose()
    }
  })
})

/* ── 界面优化 BR-04 / AC-05:输入框下的托盘与「+」菜单 ──────────────────────────────────────
   托盘(项目 · 文件 · 插件)首页、新对话页与会话页都有;「+」菜单只有 添加附件 / 计划模式 / 助手 ——
   文件与扩展搬去了托盘。判据挂在真 DOM 上:真 CodePuppyComposer、真点击,看出现了什么、打开了什么。 */
describe("界面优化 BR-04:托盘与「+」菜单", () => {
  const IDENTITY = { serverKey: STORE_SERVER_KEY, directory: DEFAULT_WORKSPACE, sessionID: "session-tray" }
  const trayOf = (host: HTMLElement) => host.querySelector<HTMLElement>("[data-codepuppy-composer-tray]")
  const trayBtn = (host: HTMLElement, name: "files" | "plugins") =>
    host.querySelector<HTMLButtonElement>(`[data-codepuppy-composer-tray] [data-tray="${name}"]`)
  const plusBtn = (host: HTMLElement) => host.querySelector<HTMLButtonElement>(".a-comp-bar .a-chip-icon")!
  const menu = (host: HTMLElement) => host.querySelector<HTMLElement>(".a-comp-auto")
  const sectionLabels = (host: HTMLElement) =>
    Array.from(host.querySelectorAll(".a-comp-auto .a-comp-sec")).map((el) => el.textContent?.trim())
  const rowTexts = (host: HTMLElement) =>
    Array.from(host.querySelectorAll(".a-comp-auto .a-auto-row")).map((el) => el.textContent ?? "")

  function mountSessionDock() {
    return mountDisposable(() =>
      createComponent(SessionComposerDock, {
        live: {
          current: () => ({ identity: IDENTITY, project: "alpha-code", title: "会话", activity: "idle" }),
          accepts: (candidate: typeof IDENTITY) =>
            candidate.serverKey === IDENTITY.serverKey &&
            candidate.directory === IDENTITY.directory &&
            candidate.sessionID === IDENTITY.sessionID,
        },
        projects: projectsApi([project("alpha-code", "/ws/a")]),
      } as never),
    )
  }
  async function mountedSession() {
    const mounted = mountSessionDock()
    for (let i = 0; i < 10_000 && !textarea(mounted.host); i++) await flush()
    expect(textarea(mounted.host), "composer 没挂起来 —— 本次测量作废").toBeTruthy()
    return mounted
  }

  test("会话页:托盘贴在输入框下面、AI 标识之上;项目固定(只写名称,不是选择器),文件与插件可点", async () => {
    const mounted = await mountedSession()
    try {
      const wrap = mounted.host.querySelector("[data-codepuppy-composer-wrap='session']")!
      expect(wrap).toBeTruthy()
      const kids = Array.from(wrap.children)
      expect(kids[0]!.hasAttribute("data-codepuppy-composer")).toBe(true)
      expect(kids[1]!.hasAttribute("data-codepuppy-composer-tray")).toBe(true)
      const tray = trayOf(mounted.host)!
      expect(tray.querySelector("button.a-ws-chip"), "会话里项目固定,不给选择器").toBeNull()
      expect(tray.querySelector("[data-tray='project']")!.textContent?.trim().length).toBeGreaterThan(0)
      expect(trayBtn(mounted.host, "files")!.textContent).toContain("文件")
      expect(trayBtn(mounted.host, "plugins")!.textContent).toContain("插件")
    } finally {
      mounted.dispose()
    }
  })

  test("「+」菜单:只有 添加附件 / 计划模式(+ 助手一节)—— 没有文件一节、扩展市场、终端行", async () => {
    const mounted = await mountedSession()
    try {
      plusBtn(mounted.host).click()
      await flush()
      expect(menu(mounted.host)!.getAttribute("data-scope")).toBe("plus")
      const rows = rowTexts(mounted.host).join("|")
      expect(rows).toContain("添加附件")
      expect(rows).toContain("计划模式")
      expect(rows).not.toContain("扩展市场")
      expect(rows).not.toContain("打开终端") // 会话页的 @ 列表里有,「+」菜单里没有(终端在右栏)
      expect(sectionLabels(mounted.host)).not.toContain("文件")
      expect(sectionLabels(mounted.host)).not.toContain("扩展")
    } finally {
      mounted.dispose()
    }
  })

  test("托盘「文件」:打开同一个弹窗,只有文件一节(原「+」菜单的文件节);再点收起;与「+」互相切换", async () => {
    const mounted = await mountedSession()
    try {
      trayBtn(mounted.host, "files")!.click()
      await flush()
      expect(menu(mounted.host)!.getAttribute("data-scope")).toBe("files")
      expect(sectionLabels(mounted.host)).toEqual(["文件"])
      expect(rowTexts(mounted.host).join("|")).not.toContain("添加附件")
      expect(trayBtn(mounted.host, "files")!.getAttribute("aria-expanded")).toBe("true")

      plusBtn(mounted.host).click() // 换成「+」的列表
      await flush()
      expect(menu(mounted.host)!.getAttribute("data-scope")).toBe("plus")
      expect(trayBtn(mounted.host, "files")!.getAttribute("aria-expanded")).toBe("false")

      plusBtn(mounted.host).click() // 再点 = 收起
      await flush()
      expect(menu(mounted.host)).toBeNull()
    } finally {
      mounted.dispose()
    }
  })

  test("「+」菜单键盘行为不变:焦点留在输入框,↓ 移动选中行,Esc 收起", async () => {
    const mounted = await mountedSession()
    try {
      const ta = textarea(mounted.host)!
      plusBtn(mounted.host).click()
      await flush()
      const active = () =>
        Array.from(mounted.host.querySelectorAll(".a-comp-auto .a-auto-row")).findIndex((el) => el.classList.contains("is-active"))
      expect(active()).toBe(0)
      ta.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowDown", bubbles: true, cancelable: true }))
      await flush()
      expect(active()).toBe(1)
      ta.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }))
      await flush()
      expect(menu(mounted.host)).toBeNull()
    } finally {
      mounted.dispose()
    }
  })

  test("托盘「文件」在没有变更文件时也会打开(摆出「输入 @关键词」的提示),不留点了没反应的按钮", async () => {
    const mounted = await mountedSession()
    try {
      trayBtn(mounted.host, "files")!.click()
      await flush()
      expect(menu(mounted.host), "文件弹窗没有打开").not.toBeNull()
      expect(mounted.host.querySelector(".a-comp-auto .a-comp-hint")?.textContent ?? "").toContain("@")
    } finally {
      mounted.dispose()
    }
  })

  // I-02:红 = @ 列表不再列已连接 MCP 服务的资源 / 模板,或选中后插进去的不是「@服务:URI」。
  test("@ 列表列出 MCP 资源与模板;点一条资源插入 @服务:URI", async () => {
    const mounted = await mountedSession()
    try {
      const input = textarea(mounted.host)!
      input.focus()
      type(input, "读一下 @")
      for (let i = 0; i < 10_000 && !sectionLabels(mounted.host).includes("MCP 资源"); i++) await flush()
      expect(sectionLabels(mounted.host)).toContain("MCP 资源")
      const rows = Array.from(mounted.host.querySelectorAll<HTMLButtonElement>(".a-comp-auto .a-auto-row"))
      const guide = rows.find((row) => row.textContent?.includes("docs · docs://guide"))
      expect(guide, "资源行").toBeTruthy()
      expect(rows.some((row) => row.textContent?.includes("record") && row.textContent?.includes("模板"))).toBe(true)
      guide!.click()
      await flush()
      expect(input.value).toBe("读一下 @docs:docs://guide ")
    } finally {
      mounted.dispose()
    }
  })

  test("托盘「插件」:打开扩展中心(原「+」菜单里「扩展市场」的同一动作)", async () => {
    const mounted = await mountedSession()
    try {
      setExtHubOpen(false)
      expect(extHubOpen()).toBe(false)
      trayBtn(mounted.host, "plugins")!.click()
      await flush()
      expect(extHubOpen()).toBe(true)
    } finally {
      setExtHubOpen(false)
      mounted.dispose()
    }
  })

  test("新对话页(首页同款):项目选择器就在托盘里,选择行为不变;输入框还没挂起来时托盘单独留着", async () => {
    setDraft({ server: STORE_SERVER_KEY, directory: "/ws/a" })
    const host = mount(() => createComponent(DraftLeaf, { projects: projectsApi([project("alpha-code", "/ws/a")]) }))
    await flush()
    await flush()
    expect(chipButton(host).closest("[data-codepuppy-composer-tray]"), "项目选择器应在托盘里").not.toBeNull()
    expect(host.querySelector("[data-codepuppy-composer-wrap='home']")!.contains(chipButton(host))).toBe(true)
    expect(trayBtn(host, "files")).not.toBeNull()
    expect(trayBtn(host, "plugins")).not.toBeNull()
    // 首页朝下的「+」菜单同样只有三类项
    plusBtn(host).click()
    await flush()
    expect(sectionLabels(host)).not.toContain("文件")
    expect(rowTexts(host).join("|")).not.toContain("扩展市场")
  })
})

// ── REQ-159 `#1322` AC2:新对话页 / 首页 chip 的「只读」尾标(顶栏胶囊的第二宿主)────
// 四态:探针未答 / 可写 / 未知 ⇒ 无标记;只有引擎明确回报 denied ⇒ 标记。沙箱没装 ⇒ 探针一次都不发。
describe("REQ-159 #1322 workspace read-only tag on the chip (AC2)", () => {
  const tag = (host: HTMLElement) => host.querySelector<HTMLElement>("[data-codepuppy-workspace-chip-readonly]")
  const sandboxOn = () => setSandboxStateForTests({ status: "ready", generation: 1, reason: "boot", fence: "applied" })
  /** 可控探针:按目录给答案,并记下问过谁。 */
  const probeStub = (answers: Record<string, "writable" | "denied" | "unknown">) => {
    const asked: string[] = []
    resetWorkspaceWritableForTests(async ({ directory }) => {
      asked.push(directory)
      const outcome = answers[directory] ?? "unknown"
      return { outcome, grant: outcome === "denied" ? "ineligible" : "granted", ...(outcome === "denied" ? { reason: "not-opened-by-you" } : {}) }
    })
    return asked
  }

  test("new-session page: the tag appears only after the fenced engine answers denied, sits between the label and the chevron, and follows the chip selection", async () => {
    sandboxOn()
    const asked = probeStub({ "/ws/a": "writable", "/ws/b": "denied" })
    const host = mount(() => createComponent(DraftLeaf, { projects: projectsApi([project("alpha-code", "/ws/a"), project("beta", "/ws/b")]) }))
    await flush()
    await flush()
    // 集合内工作区:探过、答 writable、无标记。
    expect(asked).toEqual(["/ws/a"])
    expect(tag(host)).toBeNull()

    // 选到集合外的目录(chip 选目录 → onSelect → draft.directory):探针回报 denied ⇒ 尾标当场出现。
    await openChipAndPick(host, "beta")
    await flush()
    expect(asked).toEqual(["/ws/a", "/ws/b"])
    const badge = tag(host)
    expect(badge).not.toBeNull()
    expect(badge!.textContent?.trim()).toBe("只读")
    expect(badge!.getAttribute("title")).toBe("这个文件夹不是你在 Code Puppy 里亲手打开的，助手不会改动它；用「打开项目」选中它就能写入。")
    // 位置:目录名与折叠箭头之间(同一个 chip 按钮里,尾标在箭头之前)。
    const chip = chipButton(host)
    expect(chip.contains(badge!)).toBe(true)
    const nodes = [...chip.children]
    expect(nodes.indexOf(badge!)).toBeLessThan(nodes.findIndex((el) => el.classList.contains("a-chev")))
    expect(chip.textContent).toContain("beta")

    // 切回集合内:无标记,且同代同目录不重复探。
    await openChipAndPick(host, "alpha-code")
    await flush()
    expect(tag(host)).toBeNull()
    expect(asked).toEqual(["/ws/a", "/ws/b"])
  })

  test("unknown is not read-only: probe error / unknown answer / bridge absent all render no tag; with the sandbox off the probe is never asked", async () => {
    // 未知 ⇒ 无标记
    sandboxOn()
    probeStub({ "/ws/a": "unknown" })
    const odd = mount(() => createComponent(DraftLeaf, { projects: projectsApi([project("alpha-code", "/ws/a")]) }))
    await flush()
    await flush()
    expect(tag(odd)).toBeNull()

    // 探针出错 ⇒ 无标记
    resetWorkspaceWritableForTests(async () => {
      throw new Error("bridge down")
    })
    const broken = mount(() => createComponent(DraftLeaf, { projects: projectsApi([project("alpha-code", "/ws/a")]) }))
    await flush()
    await flush()
    expect(tag(broken)).not.toBeNull() // IPC rejection carries grant-failed, even with outcome unknown.

    // 桥缺席(installApi 没给 workspaceWriteProbe)⇒ unknown ⇒ 无标记
    resetWorkspaceWritableForTests()
    const bare = mount(() => createComponent(DraftLeaf, { projects: projectsApi([project("alpha-code", "/ws/a")]) }))
    await flush()
    await flush()
    expect(tag(bare)).toBeNull()

    // 沙箱没装 ⇒ 一次都不探(非 darwin / 引擎没自报),自然无标记
    setSandboxStateForTests({ status: "ready", generation: 2, reason: "boot" })
    const asked = probeStub({ "/ws/a": "denied" })
    const off = mount(() => createComponent(DraftLeaf, { projects: projectsApi([project("alpha-code", "/ws/a")]) }))
    await flush()
    await flush()
    expect(asked).toEqual([])
    expect(tag(off)).toBeNull()
  })

  test("home page: the chip is the same host — denied on the chosen directory shows the tag", async () => {
    sandboxOn()
    const asked = probeStub({ [DEFAULT_WORKSPACE]: "writable", "/ws/b": "denied" })
    const host = mount(() => createComponent(CodePuppyHome, { projects: projectsApi([project("alpha-code", "/ws/a"), project("beta", "/ws/b")]), serverKey: () => STORE_SERVER_KEY }))
    await flush()
    await flush()
    expect(asked).toEqual([DEFAULT_WORKSPACE])
    expect(tag(host)).toBeNull()
    await openChipAndPick(host, "beta")
    await flush()
    expect(asked).toEqual([DEFAULT_WORKSPACE, "/ws/b"])
    expect(tag(host)).not.toBeNull()
    expect(chipButton(host).contains(tag(host)!)).toBe(true)
  })
})


test("R3 records the clicked project's server/directory before selecting it", async () => {
  const recorded: Array<{ server: string; directory: string }> = []
  let release!: () => void
  window.api.recordWorkspaceOpen = (input) => {
    recorded.push(input)
    return new Promise((resolve) => { release = () => resolve({ recorded: true }) })
  }
  const host = mount(() => createComponent(DraftLeaf, { projects: projectsApi([project("alpha-code", "/ws/a"), project("beta", "/ws/b")]) }))
  await flush()
  await openChipAndPick(host, "beta")
  expect(recorded).toEqual([{ server: STORE_SERVER_KEY, directory: "/ws/b" }])
  expect(draft().directory).toBe("/ws/a")
  expect(updateDraftCalls).toEqual([])
  release()
  await flush()
  await flush()
  expect(draft().directory).toBe("/ws/b")
})

test("a same-renderer denied folder becomes writable on its open notification; restore and rewritten directories only consume", async () => {
  const opened = new Set<string>()
  const records: string[] = []
  const probes: string[] = []
  let changed!: (target: { server: string; directory: string }) => void
  window.api.onWorkspaceWritableChanged = (cb) => { changed = cb; return () => {} }
  window.api.workspaceWriteProbe = async (input) => {
    probes.push(input.directory)
    return opened.has(input.directory) ? { outcome: "writable", grant: "granted" } : { outcome: "denied", grant: "ineligible", reason: "not-opened-by-you" }
  }
  window.api.recordWorkspaceOpen = async (input) => {
    records.push(input.directory)
    opened.add(input.directory)
    changed(input)
    return { recorded: true }
  }
  setSandboxStateForTests({ status: "ready", generation: 1, reason: "boot", fence: "applied" })
  const host = mount(() => createComponent(DraftLeaf, { projects: projectsApi([project("alpha-code", "/ws/a")]) }))
  await flush()
  await flush()
  expect(host.querySelector("[data-codepuppy-workspace-chip-readonly]")).not.toBeNull()
  expect(records).toEqual([])
  const before = textarea(host)
  await openChipAndPick(host, "alpha-code")
  await flush()
  expect(records).toEqual(["/ws/a"])
  expect(probes).toEqual(["/ws/a", "/ws/a"])
  expect(textarea(host)).toBe(before)
  expect(host.querySelector("[data-codepuppy-workspace-chip-readonly]")).toBeNull()
  // A renderer reload clears its cache, not main's register; no gesture/entry witness is sampled.
  resetWorkspaceWritableForTests()
  const restored = mount(() => createComponent(DraftLeaf, { projects: projectsApi([project("alpha-code", "/ws/a")]) }))
  await flush()
  await flush()
  expect(restored.querySelector("[data-codepuppy-workspace-chip-readonly]")).toBeNull()
  setDraft({ server: STORE_SERVER_KEY, directory: "/ws/rewritten" })
  document.body.click()
  await flush()
  await flush()
  expect(records).toEqual(["/ws/a"])
  expect(host.querySelector("[data-codepuppy-workspace-chip-readonly]")).not.toBeNull()
})


for (const mode of ["home", "session", "command"] as const) test(`first ${mode} work waits for this workspace's pending grant`, async () => {
  const asked: Array<{ server: string; directory: string }> = []
  let release!: () => void
  resetWorkspaceWritableForTests((input) => {
    asked.push(input)
    return new Promise((resolve) => { release = () => resolve({ outcome: "writable", grant: "granted" }) })
  })
  Object.assign(window.api, { networkEgress: {
    setTier: async () => ({ ok: true, value: { revision: 1 } }),
    listApprovals: async () => ({ ok: true, value: [] }), subscribe: () => () => {},
    settings: async () => ({ ok: true, value: { available: false } }),
    decide: async () => ({ ok: false, code: "not-found" }), revoke: async () => ({ ok: false, code: "unavailable" }),
  } })
  setSandboxStateForTests({ status: "ready", generation: 1, reason: "boot", fence: "applied" })
  commandListEntries = [{ name: "helios-brief", description: "周报", source: "skill" }]
  const projects = projectsApi([project("alpha-code", "/ws/a")])
  let submittedServer = STORE_SERVER_KEY
  const host = mode === "home" ? mount(() => createComponent(CodePuppyHome, { projects, serverKey: () => submittedServer })) : mountSessionAt(projects, STORE_SERVER_KEY, "session-9").host
  for (let i = 0; i < 10_000 && !textarea(host); i++) await flush()
  type(textarea(host)!, mode === "command" ? "/helios-brief 本周" : "first work")
  const send = () => host.querySelector<HTMLButtonElement>(".a-comp-send")!
  for (let i = 0; i < 10_000 && send().disabled; i++) await flush()
  expect(send().disabled).toBe(false)
  send().click()
  for (let i = 0; i < 6; i++) await flush()
  expect(startChatCalls.length + promptAsyncCalls.length + sessionCommandCalls.length).toBe(0)
  expect(asked).toEqual([{ server: STORE_SERVER_KEY, directory: DEFAULT_WORKSPACE }])
  submittedServer = "remote-after-the-click"
  release()
  for (let i = 0; i < 10_000 && startChatCalls.length + promptAsyncCalls.length + sessionCommandCalls.length === 0; i++) await flush()
  expect(mode === "home" ? startChatCalls.length : mode === "command" ? sessionCommandCalls.length : promptAsyncCalls.length).toBe(1)
  if (mode === "home") expect(parseRoute(navigateCalls.at(-1)!)).toMatchObject({ serverKey: STORE_SERVER_KEY })
})

test("first terminal create waits for the adapter identity's grant, while existing terminal operations remain available", async () => {
  const calls: string[] = []
  terminalSurface = { ready: () => true, all: () => [], active: () => undefined, new: () => calls.push("new"), open: (id: string) => calls.push(`open:${id}`), requestFocus: () => {}, cancelFocus: () => {}, close: async () => {} }
  let release!: () => void
  const asked: Array<{ server: string; directory: string }> = []
  resetWorkspaceWritableForTests((input) => {
    asked.push(input)
    return new Promise((resolve) => { release = () => resolve({ outcome: "writable", grant: "granted" }) })
  })
  setSandboxStateForTests({ status: "ready", generation: 1, reason: "boot", fence: "applied" })
  const { useCodePuppyTerminalEngineChannel } = await import("../src/renderer/codepuppy-ui/session-rail/terminal/terminal-engine-adapter")
  const host = mount(() => {
    const channel = useCodePuppyTerminalEngineChannel(() => ({ identity: { serverKey: STORE_SERVER_KEY, directory: "/ws/terminal", sessionID: "session-9" } }) as never)
    const button = document.createElement("button")
    button.onclick = () => { channel()!.create(); channel()!.open("existing") }
    return button
  })
  host.querySelector<HTMLButtonElement>("button")!.click()
  await flush()
  expect(calls).toEqual(["open:existing"])
  expect(asked).toEqual([{ server: STORE_SERVER_KEY, directory: "/ws/terminal" }])
  release()
  await flush()
  expect(calls).toEqual(["open:existing", "new"])
})


// Integration layer: drive the real autocomplete with the same EngineClient resource shape sampled above.
test("MCP resource refresh stays in the typed @ menu and ignores superseded workspace responses", async () => {
  const { createComposerAutocomplete } = await import("../src/renderer/codepuppy-ui/composer-autocomplete")
  const [directory, setDirectory] = createSignal<string | undefined>("/ws/a")
  const [text, setText] = createSignal("")
  type ResourceCatalog = { data: { resources: Array<{ server: string; name: string; uri: string }>; templates: Array<{ server: string; name: string; uriTemplate: string }> } }
  const requests: Array<{ directory: string; response: ReturnType<typeof Promise.withResolvers<ResourceCatalog>> }> = []
  // EngineClient 形状:@ 菜单读 `api.mcp.resource.catalog`(2.x `GET /api/mcp/resource`,资源与模板分列)。
  const sdk = {
    api: {
      agent: { list: async () => ({ data: [] }) },
      plugin: { list: async () => ({ data: [{ id: "codepuppy.ext", state: { status: "active" } }] }) },
      mcp: { resource: { catalog: (input: { location: { directory: string } }) => {
        const response = Promise.withResolvers<ResourceCatalog>()
        requests.push({ directory: input.location.directory, response })
        return response.promise
      } } },
    },
    catalog: { commands: async () => [] },
    file: { find: async () => [], status: async () => [] },
  }
  let autocomplete!: ReturnType<typeof createComposerAutocomplete>
  const mounted = mountDisposable(() => {
    autocomplete = createComposerAutocomplete({ text, setText, textarea: () => undefined, directory, sdk: () => sdk as never, command: { options: () => [] } as never, onMention: () => {} })
    return createComponent(autocomplete.Menu, {})
  })
  const respond = (index: number, name: string) => requests[index]!.response.resolve({ data: { resources: [{ server: "docs", name, uri: `docs://${name}` }], templates: [] } })
  try {
    await flush()
    autocomplete.toggleAssemble("plus")
    await flush()
    autocomplete.toggleAssemble("files")
    await flush()
    expect(requests).toHaveLength(0)
    setText("@")
    await flush()
    expect(requests.map((r) => r.directory)).toEqual(["/ws/a"])
    setText("@g")
    await flush()
    expect(requests).toHaveLength(1)
    setText("@")
    setDirectory("/ws/b")
    await flush()
    expect(requests.map((r) => r.directory)).toEqual(["/ws/a", "/ws/b"])
    respond(1, "current")
    await flush()
    expect(mounted.host.textContent).toContain("docs://current")
    respond(0, "stale")
    await flush()
    expect(mounted.host.textContent).toContain("docs://current")
    expect(mounted.host.textContent).not.toContain("docs://stale")
    // Returning to the same directory must also reject a response from an older request there.
    setDirectory("/ws/a")
    await flush()
    setText("")
    await flush()
    setText("@")
    await flush()
    respond(3, "newest")
    await flush()
    respond(2, "superseded")
    await flush()
    expect(mounted.host.textContent).toContain("docs://newest")
    expect(mounted.host.textContent).not.toContain("docs://superseded")
    setDirectory(undefined)
    await flush()
    expect(mounted.host.textContent).not.toContain("docs://newest")
  } finally {
    mounted.dispose()
    for (const request of requests) request.response.resolve({ data: { resources: [], templates: [] } })
  }
})
