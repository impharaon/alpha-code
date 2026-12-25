// 正式版整窗截图用的「窗口之外的一切」:`window.api`(main 的替身)与站在 `fetch` 后面的引擎。
// shot.ts 把它打成一段脚本,在正式入口 `src/renderer/index.html` 之前装进页面;入口、外壳、页面、样式全是产品自己的。
// 数据与原生端截图(codepuppy-desktop/tests/scenarios/native_page.rs)同一套:同一个账户、同两个模型、同一个文件夹、
// 同一段对话与同两个自动化;左栏里另有两段旧对话。
import catalogJson from "../../../ext/host/main/codepuppy-models.json"
import { BYOK_ADAPTERS } from "../../../ext/host/main/byok-adapters"
import { CODEPUPPY_SETTINGS_DEFAULTS } from "../../src/shared/settings-adapters"
import { chatOf } from "./chat"
import { installedExtensions } from "./extensions"
import * as rail from "./rail"
import * as tools from "./tools"

export type Released = { page: string; look: "light" | "dark"; font: number }
declare const window: Window & { __released: Released; __missing: string[]; __unrouted: string[]; api: unknown }

const { page, look, font } = window.__released
const missing: string[] = (window.__missing = [])
const unrouted: string[] = (window.__unrouted = [])
// stores/theme.tsx 的 THEME_STORAGE_KEYS.colorScheme(那个文件带 JSX,进不了这段脚本);shot.ts 会核对外观真的落上了。
localStorage.setItem("codepuppy.theme.color-scheme", look)
// CodePuppyOnboarding.tsx 的 DONE_KEY:这个用户已经用过了,首次引导不再出现。
localStorage.setItem("codepuppy.onboarding.done", "1")
const isRail = rail.RAIL_PAGES.includes(page)

const HOME = "/Users/me"
const FOLDER = `${HOME}/weekly-report`
const DEFAULT_FOLDER = `${HOME}/Code Puppy`
const ENGINE = "http://127.0.0.1:4096"
const NOW = Date.now()
const minutes = (n: number) => n * 60_000
/** `days` 天之后(负数为之前)的早上九点。 */
const nine = (days: number) => new Date(NOW).setHours(9, 0, 0, 0) + minutes(60 * 24 * days)

// ── main ────────────────────────────────────────────────────────────────────────────────────

/** 一台 Mac 上「运行环境」的四个组件,字段与文字同 `src/main/runtimes-ipc.ts`。 */
const runtimes = [
  { id: "libreoffice", state: "ready", version: "26.8.3", bytes: 299_927_705, actions: [] },
  { id: "sensevoice", state: "missing", version: "2024-07-17", bytes: 163_002_883, actions: ["install"] },
  { id: "cli", state: "missing", actions: ["install"] },
  { id: "wsl", state: "unsupported", detail: "只在 Windows 上可用", actions: [] },
]
/** `given` 里没有的能力照样能调用(订阅回退订函数,别的回 `undefined`),并记下名字,好知道画面缺的是哪份数据。 */
function surface(path: string, given: object): unknown {
  return new Proxy(given as Record<string, unknown>, {
    get(target, key) {
      if (typeof key !== "string" || key === "then") return undefined
      const name = path ? `${path}.${key}` : key
      if (!(key in target)) {
        const answer = (...args: unknown[]) => {
          missing.push(name)
          return args.some((arg) => typeof arg === "function") ? () => {} : Promise.resolve(undefined)
        }
        return new Proxy(answer, { get: (_, inner) => (typeof inner === "string" && inner !== "then" ? (surface(name, {}) as Record<string, unknown>)[inner] : undefined) })
      }
      const value = target[key]
      return value && typeof value === "object" && !Array.isArray(value) ? surface(name, value) : value
    },
  })
}

const listen = () => () => {}
const extensions = installedExtensions(page, NOW)
const catalog = {
  defaultModel: catalogJson.defaultModel,
  defaultPlatformModel: "deepseek-v4-flash",
  platformProvider: catalogJson.platformProvider,
  platformModels: [
    { id: "deepseek-v4-flash", name: "DeepSeek V4 Flash", brand: "deepseek", pricing: { input: 1, output: 1 }, limit: { context: 1_048_576, output: 384_000 }, imageInput: false },
    { id: "deepseek-v4-pro", name: "DeepSeek V4 Pro", brand: "deepseek", reasoning: true, pricing: { input: 4.4, output: 3.3 }, limit: { context: 1_048_576, output: 393_216 }, imageInput: false },
  ].filter(() => page !== "models-failed"),
  byokProviders: catalogJson.byokCatalog.providers.flatMap((provider) => {
    const adapter = BYOK_ADAPTERS.find((candidate) => candidate.id === provider.id)
    if (!adapter) return []
    const each = <T>(of: (model: (typeof provider.models)[number]) => T) => Object.fromEntries(provider.models.map((model) => [model.id, of(model)]))
    return [{ id: provider.id, name: provider.name, brand: provider.brand, preset: provider.preset, compat: adapter.compat, baseURL: adapter.baseURL, keyEnv: adapter.keyEnv, models: provider.models.map((model) => model.id), modelMeta: each((model) => ({ name: model.name })), imageInput: each((model) => model.image_input) }]
  }),
  presetIds: catalogJson.byokCatalog.providers.filter((provider) => provider.preset).map((provider) => provider.id),
  liveSync: { status: "cache" },
  pricingBasisModelId: page === "models-failed" ? null : "deepseek-v4-flash",
  // 「settings-problems」一页:这台电脑从未取到过平台的模型清单。
  applied: { platformFetchedAt: page === "settings-problems" ? null : new Date(NOW).toISOString(), byokVersion: catalogJson.byokCatalog.catalog_version },
  downloaded: { platformFetchedAt: new Date(NOW).toISOString(), byokVersion: catalogJson.byokCatalog.catalog_version },
}
const auth =
  page === "account-signed-out"
    ? { status: "logged-out", mode: "platform", identityEpoch: 1 }
    : { status: "logged-in", mode: "platform", platformStatus: "ready", identityEpoch: 1, account: { email: "acct_screen@example.test" } }
const day = (ago: number) => new Date(NOW - ago * 86_400_000).toISOString().slice(0, 10)
const window5h = { usedCredits: 62, limitCredits: 100, resetsInMin: 140 }
/** 这一周的额度用完了,五小时后重置。`account-bills` 是同一个账户往下滚到账单。 */
const usedUp = page === "account-used-up" || page === "account-bills"
const window7d = usedUp ? { usedCredits: 100, limitCredits: 100, resetsInMin: 300 } : { usedCredits: 38, limitCredits: 100, resetsInMin: 5000 }
const summary = {
  balanceFen: 100_000,
  walletUsedFen: 0,
  plan: { id: "pro", name: "专业版", status: "active", window5h, window7d, renewsAt: "", daysLeft: 20 },
  usage: { todayTokens: page === "account-menu" ? 1_900_000 : 0, weekTokens: 0, tasksThisMonth: 0 },
  usageSeries: page === "account-menu" ? [3, 5, 4, 8, 6, 2, 1, 7, 9, 6, 5, 8, 4, 2].map((tokens, at) => ({ date: day(13 - at), tokens: tokens * 1_000_000 })) : [],
}
/** 用掉的每一笔:几天前、种类、来源、分(额度那一笔是点数)。原生端截图(native_page.rs 的 SPENT)用同一份。 */
const SPENT = [
  [0, "usage_settled", "chat", -1250],
  [0, "usage_settled", "generate", -320],
  [0, "allowance_consumed", "chat", -8],
  [1, "usage_settled", "chat", -460],
  [1, "usage_settled", "web", -30],
  [2, "usage_settled", "chat", -2100],
  [3, "usage_settled", "vision", -540],
  [4, "usage_settled", "chat", -980],
  [4, "refund_applied", undefined, 200],
  [5, "usage_settled", "web", -75],
  [6, "usage_settled", "chat", -1310],
  [6, "payment_credited", undefined, 10_000],
] as const
const transactions = usedUp
  ? SPENT.map(([ago, kind, source, amount], at) => ({ seq: SPENT.length - at, opId: `o${at}`, kind, domain: kind === "allowance_consumed" ? "allowance" : "wallet", amount, source, createdAt: NOW - minutes(60 * 24 * ago + at) }))
  : [{ seq: 1, opId: "o1", kind: "payment_credited", domain: "wallet", amount: 100_000, createdAt: NOW - minutes(60 * 24) }]
const spentOn = (ago: number) => {
  const spendBySource: Record<string, number> = {}
  for (const [then, kind, source, amount] of usedUp ? SPENT : []) if (then === ago && kind === "usage_settled") spendBySource[source!] = (spendBySource[source!] ?? 0) - amount
  return { date: day(ago), tokens: 0, spendFen: Object.values(spendBySource).reduce((sum, fen) => sum + fen, 0), spendBySource }
}
/** 自带的密钥:这几页有一把 DeepSeek 的、一个自己的服务;`models-refused` 里还有一个服务的密钥丢了,DeepSeek 也不再认那把。 */
const isKeyed = ["models-keys", "models-refused", "models-more", "models-key"].includes(page)
const saved = (hint: string) => ({ configured: true, source: "secure-storage", hint })
const keyStatus = Object.fromEntries(catalog.byokProviders.map((provider) => [provider.id, isKeyed && provider.id === "deepseek" ? saved("0001") : { configured: false, source: "none" }]))
const endpoint = { id: "gateway", name: "公司内网网关", compat: "openai", baseURL: "https://llm.example.com/v1", models: ["gpt-5-mini"] }
const customs = [...(isKeyed ? [endpoint] : []), ...(page === "models-refused" ? [{ ...endpoint, id: "lab", name: "实验室" }] : [])]
const providerAnswers = async () =>
  page === "models-refused" ? { ok: false, reason: 'HTTP 401 · {"error":{"message":"Incorrect API key provided"}}' } : { ok: true, ms: 12 }
/** 账户服务的一次回答:`account-loading` 一直没有回,`account-failed` 连不上。 */
const accountSays = <T>(value: T): Promise<T | { error: string }> =>
  page === "account-loading" ? new Promise(() => {}) : Promise.resolve(page === "account-failed" ? { error: "network" } : value)

let settings = structuredClone(CODEPUPPY_SETTINGS_DEFAULTS)
settings.appearance.fontSize = font
let revision = 0
const store = new Map<string, string>()

const task = (id: string, name: string, expr: string, enabled: boolean, lastRun?: object) => ({
  id,
  name,
  nlText: "",
  schedule: { kind: "cron", expr },
  target: { projectDir: FOLDER },
  prompt: name,
  execution: "local",
  budget: { maxDurationMin: 15 },
  overlapPolicy: "skip",
  catchUpPolicy: "skip",
  notify: { system: true },
  enabled,
  createdAt: new Date(NOW - minutes(60 * 24 * 7)).toISOString(),
  nextFireAt: enabled ? nine(1) : null,
  running: false,
  ...(lastRun ? { lastRun, history: [lastRun] } : {}),
})
const automations = [
  task("a1", "每天汇总周报", "0 9 * * *", true, { at: new Date(nine(0)).toISOString(), status: "ok", durationMs: 149_000, summary: "已把三件事写进周报", target: { kind: "local-session", engine: "automation", sessionID: "ses_a1" } }),
  task("a2", "每周一检查未完成事项", "0 10 * * 1", false),
]

const api = {
  // 启动
  awaitInitialization: async () => ({ url: ENGINE }),
  consumeInitialDeepLinks: async () => [],
  onDeepLink: listen,
  getDefaultServerUrl: async () => null,
  getZoomFactor: async () => 1,
  getPinchZoomEnabled: async () => false,
  onZoomFactorChanged: listen,
  onPinchZoomEnabledChanged: listen,
  sidecarGeneration: { getState: async () => ({ status: "ready", generation: 1, reason: "startup", fence: "applied" }), subscribe: listen },
  startupTimeline: { mark: () => {} },
  contracts: { health: async () => null, subscribe: listen },
  recovery: { onIncident: listen },
  onMenuCommand: listen,
  engineInternalDirectories: async () => ({ scratch: [], defaultWorkspace: [DEFAULT_FOLDER] }),
  appVersion: async () => "0.3.10",
  buildIdentity: async () => ({ version: "0.3.10", channel: "prod", commit: "95b142c", date: "2026-12-16", origin: "release", os: "macOS 26.3", arch: "arm64", engine: "2.6.7" }),
  endpoints: async () => null,
  environment: async () => ({ environment: "prod" }),
  updater: { subscribe: async () => () => {}, check: async () => ({ status: "idle" }) },
  setTitlebar: async () => {},
  setBackgroundColor: async () => {},
  acknowledgeDeepLinks: async () => {},
  getWindowFocused: async () => true,
  // 存储与设置
  storeGet: async (name: string, key: string) => store.get(`${name}\n${key}`) ?? null,
  storeSet: async (name: string, key: string, value: string) => void store.set(`${name}\n${key}`, value),
  storeDelete: async (name: string, key: string) => void store.delete(`${name}\n${key}`),
  settings: {
    read: async () => ({ ok: true, value: settings, revision: `s${revision}` }),
    validate: async () => ({ ok: true }),
    write: async (input: { value: typeof settings }) => ((settings = input.value), { ok: true, value: settings, revision: `s${++revision}` }),
  },
  installedEditors: async () => [],
  ...(isRail ? { workspaceFile: rail.workspaceFile } : {}),
  extensionStorage: { snapshot: async () => ({ ok: true }), inspect: async () => ({ ok: true }) },
  // 工作区
  workspaceDefaultDir: async () => DEFAULT_FOLDER,
  workspaceEnsureDefault: async () => ({ ok: true, dir: DEFAULT_FOLDER }),
  recordWorkspaceOpen: async () => ({ ok: true }),
  onWorkspaceWritableChanged: listen,
  workspaceWriteProbe: async () => ({ state: "writable" }),
  describeDirectoryAccess: async () => ({ ok: false }),
  // 账户与模型
  auth: { getState: async () => auth, subscribe: (cb: (state: typeof auth) => void) => (queueMicrotask(() => cb(auth)), () => {}), onError: listen },
  account: {
    onRefresh: listen,
    summary: () => accountSays(summary),
    dailyUsage: () => accountSays({ days: [6, 5, 4, 3, 2, 1, 0].map(spentOn) }),
    transactions: () => accountSays({ transactions }),
  },
  models: { catalog: async () => catalog, subscribeCatalog: listen, refreshHealth: async () => ({ platform: page === "settings-problems" ? { code: "http-503" } : null, byok: null }), subscribeRefreshHealth: listen, refresh: async () => {} },
  providers: { keyStatus: async () => ({ ...keyStatus, ...(isKeyed ? { gateway: saved("0002") } : {}) }), listCustom: async () => customs, test: providerAnswers, testSaved: providerAnswers },
  moderation: { check: async () => false },
  sessionInspector: {
    // 答完一轮才有水位;1% 与原生端截图里那段对话相同。
    contextBreakdown: async () => (chat.isRunning || waits ? { ok: false, code: "unavailable", message: "" } : { ok: true, usedTokens: 1_310, windowTokens: 131_072 }),
    contextDetail: async () => ({ ok: false, code: "unavailable", message: "" }),
    stats: async () => ({ ok: false, code: "unavailable", message: "" }),
  },
  // 后台
  activity: { snapshot: async () => ({ revision: 1, items: [] }), onUpdate: listen },
  memory: { list: async () => [], onChange: listen },
  runtimes: { status: async () => runtimes, onChange: listen },
  mcp: { consents: async () => [], onConsentsChanged: listen, tasks: async () => [], onTaskChanged: listen, toolView: async () => undefined, toolIcons: async () => ({}) },
  mcpView: { act: async () => ({ ok: false }), subscribe: listen },
  networkEgress: { subscribe: listen, listApprovals: async () => ({ ok: true, value: [] }), settings: async () => ({ ok: true, value: tools.egressSettings }) },
  toolPolicy: tools.toolPolicy,
  connectorLaunch: { subscribe: listen, list: async () => [] },
  cloud: { onRunSaved: listen, onRunState: listen, onEvent: listen, onArtifactProgress: listen, videoUploads: async () => [] },
  automations: {
    list: async () => ({ tasks: structuredClone(automations), state: { pausedAll: false }, loginItem: false }),
    onEvent: listen,
    cloudSync: async () => ({ schedules: null, pulled: { pulled: 0 } }),
    loginItem: async () => ({ openAtLogin: false }),
    connection: async () => ({ serverKey: "automation", url: "http://127.0.0.1:1" }),
  },
  // 定制中心
  extensions: { status: async () => extensions.status, onStatusChanged: listen, discoverExternalCandidates: async () => [] },
  ext: {
    hostCode: { view: async () => ({ ok: true, value: [] }) },
    listInstalls: async () => ({ global: [], project: [], warnings: [] }),
    sessionGrants: async () => ({ grants: [] }),
    onSessionGrantsEnded: listen,
    factorySkillIds: async () => [],
    inventoryView: async () => ({ catalogVersion: null, catalogChannel: null, rows: [], warnings: [] }),
    installedPackages: async () => ({ ok: true, packages: extensions.installed }),
    entityDetail: extensions.detail,
    packageAuthorization: async () => ({ ok: true, items: [] }),
    nativeSources: async () => ({ ok: true, rows: [] }),
    advisoryActive: async () => ({ ids: [], fresh: true }),
    remoteCatalog: async () => extensions.catalog,
    packageDetail: extensions.packageDetail,
    configHealth: async () => ({ broken: false }),
    checkRuntime: async () => ({ ok: true }),
    officeRuntime: async () => ({ ready: true }),
    hubView: async () => ({ directory: "/", rows: [], warnings: [] }),
    onHubViewChanged: listen,
    onSourcesSearchProgress: listen,
    trustCheck: async () => ({ prompted: false, granted: true }),
    builtinRead: async () => ({ gov: { version: 1, mode: "denylist", skills: { deny: [], allowFactory: [] }, ...extensions.builtin }, protection: { hard: [], codepuppyInjected: [], confirm: ["build"] }, factoryDenied: [] }),
    checkPackageUpdates: async () => extensions.updates,
  },
}
Object.defineProperty(window, "api", { configurable: true, value: surface("", api) })

// ── 引擎 ─────────────────────────────────────────────────────────────────────────────────────

const waits = page === "approval"
/** 等批准的那一页在「请求审批」档下,与原生端相同;别的页在出厂的「自动」档。 */
const agent = waits ? "codepuppy-ask" : "build"
const model = { id: "deepseek-v4-flash", providerID: catalogJson.platformProvider.id }
const session = (id: string, title: string, age: number, directory = FOLDER) => ({
  id,
  projectID: directory === FOLDER ? "prj_1" : "prj_0",
  location: { directory },
  title,
  agent,
  model,
  cost: 0,
  tokens: { input: 0, output: 0, reasoning: 0, cache: { read: 0, write: 0 } },
  time: { created: NOW - minutes(age), updated: NOW - minutes(age) },
})
const CHAT = "ses_chat"
const COMMAND = "ls -la"
/** 本机插件给每次工具调用写的来源(ext/src/policy/display.ts);形状取自 src/main/unattended-run.messages.fixture.json。 */
const codepuppyDisplay = { identity: { source: "builtin", origin: "", name: "shell" }, technicalId: "shell", authority: { kind: "not-asserted" }, location: { kind: "local" } }
const tool = (status: string) => ({
  type: "tool",
  id: "call_1",
  name: "shell",
  state:
    status === "completed"
      ? { status, input: { command: COMMAND, description: "列出文件夹里的文件" }, content: [{ type: "text", text: "notes.txt" }], metadata: { exit: 0, codepuppyDisplay } }
      : { status, input: { command: COMMAND, description: "列出文件夹里的文件" }, content: [], metadata: { codepuppyDisplay } },
  time: { created: NOW - 9000, ran: NOW - 8000, ...(status === "completed" ? { completed: NOW - 7000 } : {}) },
})
const asked = { id: "msg_01", type: "user", text: "看看这个文件夹里有什么，再用一句话说明这份周报", time: { created: NOW - 10_000 } }
const answered = (content: unknown[], completed: boolean) => ({ id: "msg_02", type: "assistant", agent, model, content, time: { created: NOW - 9500, ...(completed ? { completed: NOW - 5000 } : {}) } })
const messages = {
  [CHAT]: waits
    ? [asked, answered([{ type: "text", text: "我先看看文件夹里有什么。" }, tool("running")], false)]
    : [asked, answered([{ type: "text", text: "我先看看文件夹里有什么。" }, tool("completed"), { type: "text", text: page === "block" ? rail.TABLE : "文件夹里只有一份 **notes.txt**。这份周报说明了三件事：\n\n1. 原生窗口已经画出来\n2. 输入法可以组字\n3. 明暗两种外观都看过\n\n```bash\ncat notes.txt\n```" }], true)],
} as Record<string, unknown[]>
const chat = chatOf(page, { now: NOW, session: CHAT, agent, model })
if (chat.messages) messages[CHAT] = chat.messages
const sessions = [session(CHAT, "看看周报文件夹", 1), session("ses_2", "把周报改成三段", 60 * 5), session("ses_3", "整理上周的会议记录", 60 * 26, DEFAULT_FOLDER)]
const permissions = waits ? [{ id: "per_1", sessionID: CHAT, action: "shell", resources: [COMMAND], save: ["ls *"], source: { type: "tool", messageID: "msg_02", id: "call_1" }, metadata: { command: COMMAND } }] : []
const directoryOf = (url: URL) => url.searchParams.get("location[directory]") ?? DEFAULT_FOLDER
const project = (directory: string) => ({ id: directory === FOLDER ? "prj_1" : "prj_0", canonical: directory, time: { created: NOW, updated: NOW }, ...(isRail ? { vcs: "git" } : {}) })
const shells: object[] = []
if (isRail) rail.serveTerminal(ENGINE)
const listed = catalog.platformModels.map((item) => ({
  id: item.id,
  modelID: item.id,
  providerID: model.providerID,
  name: item.name,
  status: "active",
  enabled: true,
  variants: [],
  cost: [{ input: 1, output: 1, cache: { read: 0, write: 0 } }],
  limit: { context: 128_000, output: 32_000 },
  capabilities: { tools: true, input: ["text"], output: ["text"] },
  time: { released: NOW },
}))

/** 引擎自带的助手与它们自己的说明(packages/core/src/plugin/{agent,plan}.ts),和自动化用的内部助手。 */
const AGENTS = {
  build: "The default agent. Executes tools based on configured permissions.",
  explore: "Read-only search agent for broad searches, when an answer means looking across many files, directories, or naming conventions and you only need the conclusion, not the file contents. It works from excerpts rather than whole files, so it finds code but doesn't review or audit it.",
  general: "General-purpose agent for researching complex questions and executing multi-step tasks. Use this agent to execute multiple units of work in parallel.",
  plan: "Read-only agent for exploring the codebase and planning work before implementation.",
  "codepuppy-ask": undefined,
}

const routes: Array<[string, RegExp, (url: URL, match: RegExpMatchArray) => unknown]> = [
  ["GET", /^\/api\/info$/, () => ({ version: "2.2.5" })],
  ["GET", /^\/api\/location$/, (url) => ({ directory: directoryOf(url), project: project(directoryOf(url)) })],
  ["GET", /^\/api\/project$/, () => [project(FOLDER), project(DEFAULT_FOLDER)]],
  ["GET", /^\/api\/session$/, (url) => {
    const [id, directory] = [url.searchParams.get("project"), url.searchParams.get("directory")]
    const search = url.searchParams.get("search")
    return { data: sessions.filter((item) => (!id || item.projectID === id) && (!directory || item.location.directory === directory) && (!search || item.title.includes(search))), cursor: {} }
  }],
  ["GET", /^\/api\/session\/active$/, () => ({ data: waits || chat.isRunning ? { [CHAT]: {} } : {} })],
  ["GET", /^\/api\/session\/([^/]+)$/, (_, m) => ({ data: sessions.find((item) => item.id === m[1]) })],
  ["GET", /^\/api\/session\/([^/]+)\/message$/, (url, m) => ({ data: url.searchParams.get("order") === "asc" ? (messages[m[1]!] ?? []) : [...(messages[m[1]!] ?? [])].reverse(), cursor: {} })],
  ["GET", /^\/api\/session\/([^/]+)\/inbox$/, () => ({ data: chat.inbox })],
  ["GET", /^\/api\/session\/([^/]+)\/diff$/, () => ({ data: isRail ? rail.CHANGES : [] })],
  ["GET", /^\/api\/session\/([^/]+)\/permission$/, () => ({ data: permissions })],
  ["GET", /^\/api\/permission\/request$/, () => ({ data: permissions })],
  ["GET", /^\/api\/form$/, () => ({ data: chat.forms })],
  ["GET", /^\/api\/mcp$/, () => ({ data: [] })],
  ["GET", /^\/api\/mcp\/resource$/, () => ({ data: { resources: [], templates: [] } })],
  ["GET", /^\/api\/agent$/, () => ({ data: [...Object.entries(AGENTS).map(([id, description]) => ({ id, description, mode: "primary" })), ...chat.agents].map((one) => ({ name: one.id, hidden: false, request: { settings: {} }, permissions: [], ...one })) })],
  ["GET", /^\/api\/(command|skill)$/, (_, m) => ({ data: m[1] === "command" ? chat.commands : [] })],
  ["GET", /^\/api\/provider\/([^/]+)$/, (_, m) => ({ data: { id: m[1], name: "Code Puppy", settings: {} } })],
  ["GET", /^\/api\/provider$/, () => ({ data: [{ id: model.providerID, name: "Code Puppy", settings: {} }] })],
  ["GET", /^\/api\/model$/, () => ({ data: listed })],
  ["GET", /^\/api\/model\/default$/, () => ({ data: listed[0] })],
  ["GET", /^\/api\/vcs$/, () => ({ data: { branch: {} } })],
  ["GET", /^\/api\/vcs\/(status|diff)$/, () => ({ data: [] })],
  ["GET", /^\/api\/fs\/(list|find)$/, (url) => ({ data: isRail ? rail.listed(url.searchParams.get("path") ?? "") : [{ path: "notes.txt", type: "file" }] })],
  ["GET", /^\/api\/pty$/, () => ({ data: shells })],
  ["POST", /^\/api\/pty$/, (url) => {
    const shell = { id: `pty_${shells.length + 1}`, title: `Terminal ${shells.length + 1}`, command: "/bin/zsh", args: [], cwd: directoryOf(url), status: "running", pid: 1 }
    shells.push(shell)
    return { data: shell }
  }],
  ["GET", /^\/api\/pty\/([^/]+)$/, () => ({ data: shells[0] })],
  ["PUT", /^\/api\/pty\/([^/]+)$/, () => ({ data: shells[0] })],
  ["POST", /^\/api\/pty\/([^/]+)\/connect-token$/, () => ({ data: { ticket: "t" } })],
]
const real = window.fetch.bind(window)
window.fetch = (async (input: RequestInfo | URL, init?: RequestInit) => {
  const url = new URL(input instanceof Request ? input.url : String(input), location.href)
  if (url.origin !== ENGINE) return real(input, init)
  const method = init?.method ?? (input instanceof Request ? input.method : "GET")
  if (url.pathname === "/api/event") {
    const connected = new TextEncoder().encode(`data: ${JSON.stringify({ type: "server.connected", data: {} })}\n\n`)
    return new Response(new ReadableStream({ start: (controller) => controller.enqueue(connected) }), { headers: { "content-type": "text/event-stream" } })
  }
  // 左栏还列着、引擎里已经没有了的那段对话。
  if (page === "gone" && url.pathname.startsWith("/api/session/ses_2")) {
    return Response.json({ _tag: "SessionNotFoundError", sessionID: "ses_2", message: "Session not found: ses_2" }, { status: 404 })
  }
  for (const [verb, pattern, answer] of routes) {
    const match = url.pathname.match(pattern)
    if (verb === method && match) return Response.json(answer(url, match))
  }
  unrouted.push(`${method} ${url.pathname}`)
  return method === "GET" ? Response.json({ message: "unrouted" }, { status: 500 }) : new Response(null, { status: 204 })
}) as typeof window.fetch
