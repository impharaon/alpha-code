// 页面级视觉 harness 入口(新外壳 · 本车道各面)。场景经 `?scene=` 选择,`?theme=dark` 切深色。
// 挂的全是生产组件(SessionTimelineView / PermissionDialog / CodePuppyComposerRuntime /
// CodePuppyOnboarding / AutomationsPage / SettingsPage),只有数据与 IPC 是桩;
// 顶栏 / 窄轨 / 侧栏由 `.pv-*` 画的静态占位代替(那是壳车道的东西,这里只用来核对页面的位置与留白)。
import type { ApprovalRequest as PermissionV2Request } from "../src/shared/engine-types"
import { render } from "solid-js/web"
import { createSignal, For, type JSX } from "solid-js"
import { MemoryRouter, Route } from "@solidjs/router"
import catalogJson from "../../ext/host/main/codepuppy-models.json"
import producer from "../../codepuppy-contracts-consumer/vendor/alpha-platform/contracts/v4/fixtures/producer/model-catalog.json"
import { BYOK_ADAPTERS } from "../../ext/host/main/byok-adapters"
import type { EffectiveCatalog, ProviderKeyStatus } from "../../ext/host/shared/codepuppy-model-types"
import type { AccountSummary } from "../src/preload/types"
import { installPreloadStub } from "../test-component/preload-stub"
import { projectTimelineRows, type TimelineRow } from "../src/renderer/codepuppy-ui/session-timeline/timeline-model"
import { SessionTimelineView } from "../src/renderer/codepuppy-ui/session-timeline/session-timeline-view"
import { PermissionDialog } from "../src/renderer/codepuppy-ui/PermissionDialog"
import { CodePuppyComposerRuntime } from "../src/renderer/codepuppy-ui/codepuppy-composer"
import { CodePuppyOnboarding } from "../src/renderer/codepuppy-ui/CodePuppyOnboarding"
import { AutomationsPage, AutomationsSidebar } from "../src/renderer/features/automations"
import { AppShell as Frame, EntityDetailHeader, Icon, StatusIndicator, Switch } from "../src/renderer/design-system"
import { SHELL_MODULES } from "../src/renderer/shell/app-shell"
import { TopbarRight } from "../src/renderer/shell/topbar"
import { RailAccountMenu } from "../src/renderer/shell/rail-menu"
import { putProblem } from "../src/renderer/codepuppy-ui/problems"
import { ActivityPill } from "../src/renderer/features/activity"
import { RichMarkdown } from "../src/renderer/features/timeline"
import { SessionDock } from "../src/renderer/features/session-dock"
import { Tooltip } from "../src/renderer/codepuppy-ui/Tooltip"
import { setAutomationOpen } from "../src/renderer/automations/automation-state"
import { createSettingsStore, SettingsPage } from "../src/renderer/features/settings"
import { CODEPUPPY_SETTINGS_DEFAULTS } from "../src/shared/settings-adapters"
import { setLocale, t } from "../src/renderer/i18n"
// 与外壳同口径:app-shell.tsx 在根部导入一次设计系统样式(含唯一令牌源),页面里的设计系统组件才有版式。
import "../src/renderer/design-system/components.css"
import "../src/renderer/codepuppy-ui/base.css"
import "../src/renderer/codepuppy-ui/home.css"
import "../src/renderer/codepuppy-ui/composer-reskin.css"
import "../src/renderer/codepuppy-ui/session-workspace/session-workspace.css"
import "../src/renderer/extensions/extension-hub.css"
import "./harness.css"
import "./pages.css"

const params = new URLSearchParams(location.search)
const scene = params.get("scene") ?? "session"
if (params.get("theme") === "dark") document.documentElement.dataset.colorScheme = "dark"
setLocale("zh")

// ── 桩:模型目录 / 账户 / 登录(与 main.tsx 同口径,只为输入框与引导页能挂) ─────────────────
const catalog = {
  defaultModel: catalogJson.defaultModel,
  defaultPlatformModel: catalogJson.defaultPlatformModel,
  platformProvider: catalogJson.platformProvider,
  platformModels: producer.value.data.map((row) => ({
    id: row.id,
    name: row.display.name,
    brand: row.display.brand,
    ...("reasoning" in row.display && row.display.reasoning ? { reasoning: true } : {}),
    ...("variants" in row.display ? { variants: row.display.variants } : {}),
    pricing: row.pricing_multiplier,
  })),
  byokProviders: catalogJson.byokCatalog.providers.flatMap((provider) => {
    const adapter = BYOK_ADAPTERS.find((candidate) => candidate.id === provider.id)
    if (!adapter) return []
    return [
      {
        id: provider.id,
        name: provider.name,
        preset: provider.preset,
        compat: adapter.compat,
        baseURL: adapter.baseURL,
        keyEnv: adapter.keyEnv,
        pico: adapter.pico,
        models: provider.models.map((model) => model.id),
        modelMeta: Object.fromEntries(provider.models.map((model) => [model.id, { name: model.name }])),
        imageInput: Object.fromEntries(provider.models.map((model) => [model.id, model.image_input])),
      },
    ]
  }),
  presetIds: catalogJson.byokCatalog.providers.filter((provider) => provider.preset).map((provider) => provider.id),
  liveSync: { status: "cache" },
  pricingBasisModelId: producer.value.pricing_basis_model_id,
  applied: { platformFetchedAt: "2026-10-30T00:00:00Z", byokVersion: catalogJson.byokCatalog.catalog_version },
  downloaded: { platformFetchedAt: "2026-10-30T00:00:00Z", byokVersion: catalogJson.byokCatalog.catalog_version },
} as unknown as EffectiveCatalog
const keys = Object.fromEntries(
  catalog.byokProviders.map((p) => [p.id, { configured: p.id === "deepseek", source: p.id === "deepseek" ? "keychain" : "none" }]),
) as ProviderKeyStatus
const summary = { balanceFen: 0, walletUsedFen: 0, plan: { id: "none", status: "none" }, usage: { todayTokens: 0, weekTokens: 0, tasksThisMonth: 0 }, usageSeries: [] } as unknown as AccountSummary
const signedOut = scene === "onboarding"
installPreloadStub({
  catalog,
  account: summary,
  providerKeys: keys,
  auth: (signedOut ? { status: "logged-out", mode: "byok" } : { status: "logged-in", mode: "platform" }) as never,
})

const fixtureTasks = [
  { id: "a1", name: "检查未处理的 TODO", nlText: "", schedule: { kind: "cron", expr: "0 9 * * *" }, target: { projectDir: "/Users/me/orbit-web" }, prompt: "检查 TODO", execution: "local", budget: { maxDurationMin: 15 }, overlapPolicy: "skip", catchUpPolicy: "skip", notify: { system: true }, enabled: true, createdAt: "2026-11-01T00:00:00.000Z", nextFireAt: Date.now() + 86_400_000, running: false, lastRun: { at: new Date().toISOString(), status: "ok", summary: "完成" },
    // 任务详情的运行表:成功(回复首行)、失败(带重试)、手动停止各一行,会话可打开。
    history: [
      { at: new Date().toISOString(), status: "ok", durationMs: 149_000, summary: "找到 3 处未处理的 TODO，已列成清单", target: { kind: "local-session", engine: "automation", sessionID: "ses_a1" } },
      { at: new Date(Date.now() - 86_400_000).toISOString(), status: "failed", durationMs: 41_000, summary: "x", reasonCode: "automation-run-not-ready" },
      { at: new Date(Date.now() - 2 * 86_400_000).toISOString(), status: "stopped", durationMs: 63_000, summary: "已手动停止" },
      // execution-feedback #runs:很长的一行摘要也只占一行,「查看结果」照样在右边、点得开。
      { at: new Date(Date.now() - 3 * 86_400_000).toISOString(), status: "ok", durationMs: 95_000, summary: "汇总了 orbit-web 与 weekly-report 两个项目本周所有未处理的 TODO、FIXME 与待评审的变更，并按负责人和截止日期分组写成一份清单，附上每一处的文件位置与上下文说明" },
    ] },
  { id: "a2", name: "汇总上周提交写成周报", nlText: "", schedule: { kind: "cron", expr: "0 10 * * 1" }, target: { projectDir: "/Users/me/weekly-report" }, prompt: "周报", execution: "local", budget: { maxDurationMin: 15 }, overlapPolicy: "skip", catchUpPolicy: "skip", notify: { system: true }, enabled: true, createdAt: "2026-11-01T00:00:00.000Z", nextFireAt: Date.now() + 5 * 86_400_000, running: false, lastRun: { at: "2026-11-11T09:00:00.000Z", status: "failed", summary: "x" } },
  { id: "a3", name: "清理过期的预览分支", nlText: "", schedule: { kind: "cron", expr: "0 3 1 * *" }, target: { projectDir: "/Users/me/orbit-web" }, prompt: "清理", execution: "local", budget: { maxDurationMin: 15 }, overlapPolicy: "skip", catchUpPolicy: "skip", notify: { system: true }, enabled: false, createdAt: "2026-11-01T00:00:00.000Z", nextFireAt: null, running: false },
]
// execution-feedback #runs 的计数与「查看全部」(?runs=mixed):a1 再加待确认、已跳过、超时与更早的成功,共 13 次;
// 待确认那一次「重新查看」后变成已完成(只改这一条,计数跟着变)。
if (params.get("runs") === "mixed") {
  const hour = 3_600_000
  const a1 = fixtureTasks[0]!
  const [latest, ...older] = a1.history
  a1.history = [
    latest!,
    { at: new Date(Date.now() - hour).toISOString(), status: "unconfirmed", runId: "run_u", summary: "没读到最终结果" },
    { at: new Date(Date.now() - 2 * hour).toISOString(), status: "skipped-overlap", summary: "上一次还在运行，跳过" },
    ...older,
    { at: new Date(Date.now() - 4 * 86_400_000).toISOString(), status: "timeout", durationMs: 900_000, summary: "超时" },
    ...Array.from({ length: 6 }, (_, index) => ({ at: new Date(Date.now() - (5 + index) * 86_400_000).toISOString(), status: "ok", durationMs: 60_000, summary: `第 ${index + 1} 次更早的成功` })),
  ] as typeof a1.history
}
const recheckRecord = async (id: string, runId: string) => {
  const record = fixtureTasks.find((task) => task.id === id)?.history?.find((item) => (item as { runId?: string }).runId === runId)
  if (!record) return { ok: false }
  Object.assign(record, { status: "ok", durationMs: 120_000, summary: "补核后读到：已完成" })
  return { ok: true, record: { ...record } }
}
// #shell-automations 左栏:再加一条正在跑的(两分钟前开始)与一条云端任务,四种第二行都出现。
const sidebarTasks = [
  ...fixtureTasks,
  { ...fixtureTasks[0]!, id: "a4", name: "依赖安全巡检", running: true, runningSince: Date.now() - 134_000 },
  { ...fixtureTasks[0]!, id: "a5", name: "每周汇总线上报错并分组成一份很长很长的报告", execution: "cloud", cloudScheduleId: "sched_a5" },
]
const stubbed = (window as unknown as { api: Record<string, unknown> }).api
Object.defineProperty(window, "api", {
  configurable: true,
  writable: true,
  value: {
  ...stubbed,
  automations: {
    // 每次给一份新拷贝(与真 IPC 一样):「重新查看」改了记录后重新列出,画面拿到的是新对象。
    list: async () => ({ tasks: structuredClone(scene === "automations-sidebar" ? sidebarTasks : fixtureTasks), state: { pausedAll: false }, loginItem: false }),
    onEvent: () => () => {},
    cloudSync: async () => ({ schedules: null, pulled: { pulled: 0 } }),
    loginItem: async () => ({ openAtLogin: false }),
    pauseAll: async () => ({ ok: true }),
    // automations-page.browser.test.ts 断言「立即运行」只跑一次:调用记在页面上供它读。
    runNow: async (id: string) => {
      const calls = ((window as unknown as { __runNowCalls?: string[] }).__runNowCalls ??= [])
      calls.push(id)
      return { ok: true }
    },
    stop: async () => ({ ok: true }),
    // automations-page.browser.test.ts 断言新建表单保存的计划就是画面上显示的那一个:存下来供它读。
    save: async (task: unknown) => {
      ;((window as unknown as { __saveCalls?: unknown[] }).__saveCalls ??= []).push(task)
      return { ok: true }
    },
    connection: async () => ({ serverKey: "automation", url: "http://127.0.0.1:1" }),
    recheck: recheckRecord,
  },
  workspaceDefaultDir: async () => "/Users/me/default-ws",
  // #topbar-activity 场景:三条在途的后台活动(云端任务名很长、连接器任务、带总量的组件下载)。
  activity: {
    snapshot: async () => ({
      revision: 1,
      items: [
        { id: "cr", kind: "cloud-run", title: "竞品周报:汇总五家竞品本周的价格与功能变化并写成一份对比报告", status: "running", cancellable: true, startedAt: Date.now() - 252_000, updatedAt: Date.now(), origin: { directory: "/Users/me/orbit-web", sessionID: "ses_1" } },
        { id: "mq", kind: "mcp-task", title: "同步 GitHub 议题", status: "running", cancellable: true, startedAt: Date.now() - 30_000, updatedAt: Date.now(), progress: { done: 128, total: 300, unit: "steps" } },
        { id: "dl", kind: "runtime-download", title: "下载文档转换组件", status: "running", cancellable: true, startedAt: Date.now() - 60_000, updatedAt: Date.now(), progress: { done: 86 * 1024 * 1024, total: 212 * 1024 * 1024, unit: "bytes" } },
      ],
    }),
    onUpdate: () => () => {},
    cancel: async () => ({ ok: true }),
  },
  },
})

// ── 对话页数据 ─────────────────────────────────────────────────────────────────
const now = Date.now()
const display = (name: string) =>
  ({
    identity: { source: "plugin", origin: "@codepuppy/ext", name: `codepuppy_hub_${name}` },
    technicalId: `alias_${name}`,
    authority: { kind: "codepuppy-bundled", bindingId: "verified-bundle", evidenceDigest: "verified-digest" },
    readable: `codepuppy:hub_${name}`,
  }) as never
const builtin = (name: string) => ({ identity: { source: "builtin", origin: "", name }, technicalId: name, authority: { kind: "not-asserted" } })
const part = (id: string, messageID: string, tool: string, state: Record<string, unknown>, disp?: unknown) => ({
  id,
  sessionID: "ses_1",
  messageID,
  type: "tool",
  callID: `call_${id}`,
  tool,
  display: disp ?? builtin(tool),
  state,
})
const text = (id: string, messageID: string, body: string) => ({ id, sessionID: "ses_1", messageID, type: "text", text: body })
const msgUser = (id: string, at: number) => ({ id, sessionID: "ses_1", role: "user", time: { created: at }, agent: "build", model: { providerID: "deepseek", modelID: "deepseek-reasoner" } })
const msgAsst = (id: string, parent: string, at: number, completed?: number) => ({
  id,
  sessionID: "ses_1",
  role: "assistant",
  time: { created: at, ...(completed ? { completed } : {}) },
  parentID: parent,
  modelID: "deepseek-reasoner",
  providerID: "deepseek",
  mode: "build",
  agent: "build",
  path: { cwd: "/tmp", root: "/tmp" },
  cost: 0,
  tokens: { input: 1000, output: 1400, reasoning: 100, cache: { read: 0, write: 0 } },
})
const installMeta = { install: { name: "Figma 读取", source: "claude-marketplace" }, stage: "awaiting-approval" }

function sessionRows(): TimelineRow[] {
  const t0 = now - 600_000
  const t1 = now - 120_000
  const parts: Record<string, unknown[]> = {
    u1: [text("tu1", "u1", "帮我装一个能读 Figma 设计稿的插件。")],
    a1: [
      part("p_inst", "a1", "unrelated-alias", { status: "error", input: { id: "cand_1" }, error: "The user declined this tool call", metadata: installMeta, time: { start: 1, end: 2 } }, display("install")),
      text("ta1", "a1", "好的，这次没有安装。需要的话随时再告诉我。"),
    ],
    u2: [text("tu2", "u2", "那先把定价表改成从配置读取，价格别再写死在组件里。")],
    a2: [
      { id: "r1", sessionID: "ses_1", messageID: "a2", type: "reasoning", text: "先找出价格写死在哪些组件里，再把它们收进一份配置", time: { start: 0, end: 3000 } },
      part("p_g", "a2", "grep", { status: "completed", input: { pattern: "price" }, output: "src/pages/Pricing.tsx:12", title: "price", metadata: { matches: 4 }, time: { start: 0, end: 800 } }),
      part("p_r", "a2", "read", { status: "completed", input: { filePath: "/tmp/src/pages/Pricing.tsx" }, output: "export const Pricing = () => null", title: "Pricing.tsx", metadata: {}, time: { start: 0, end: 300 } }),
      part("p_w", "a2", "write", { status: "completed", input: { filePath: "/tmp/src/config/pricing.ts", content: "export const prices = {}\n" }, output: "ok", title: "pricing.ts", metadata: {}, time: { start: 0, end: 300 } }),
      part("p_e", "a2", "edit", { status: "completed", input: { filePath: "/tmp/src/pages/Pricing.tsx", oldString: "a", newString: "b" }, output: "ok", title: "Pricing.tsx", metadata: {}, time: { start: 0, end: 300 } }),
      part("p_b1", "a2", "bash", { status: "completed", input: { command: "bun test pricing" }, output: "ok", title: "bun test pricing", metadata: { exit: 0 }, time: { start: 0, end: 4000 } }),
      part("p_b2", "a2", "bash", { status: "running", input: { command: "bun run build && bun run preview" }, title: "bash", time: { start: now - 14_000 } }),
    ],
  }
  return projectTimelineRows({
    messages: [msgUser("u1", t0), msgAsst("a1", "u1", t0 + 1000, t0 + 5000), msgUser("u2", t1), msgAsst("a2", "u2", t1 + 1000)] as never,
    partsOf: (id: string) => (parts[id] ?? []) as never,
    status: "busy",
  })
}

// #timeline-rich-blocks「本轮产出」:一个结束的回合,改过四个文件(一个名字很长,两个同名在不同目录)。
function turnFilesRows(): TimelineRow[] {
  const t0 = now - 300_000
  const user = {
    ...msgUser("u_tf", t0),
    summary: {
      diffs: [
        { file: "CHANGELOG.md", additions: 42, deletions: 3 },
        { file: "docs/reports/2026-q4-quarterly-business-review-with-regional-breakdown-final.md", additions: 210, deletions: 0 },
        { file: "src/pages/index.ts", additions: 6, deletions: 1 },
        { file: "src/config/index.ts", additions: 12, deletions: 0 },
      ],
    },
  }
  const parts: Record<string, unknown[]> = {
    u_tf: [text("tu_tf", "u_tf", "根据本周合并的拉取请求写发布说明。")],
    a_tf: [text("ta_tf", "a_tf", "已经写好发布说明。")],
  }
  return projectTimelineRows({
    messages: [user, msgAsst("a_tf", "u_tf", t0 + 1000, t0 + 45_000)] as never,
    partsOf: (id: string) => (parts[id] ?? []) as never,
    status: "idle",
  })
}

function installRows(): TimelineRow[] {
  const mk = (id: string, status: "running" | "error", name: string) => ({
    u: msgUser(`u_${id}`, now - 60_000),
    a: msgAsst(`a_${id}`, `u_${id}`, now - 59_000),
    parts: [
      part(`p_${id}`, `a_${id}`, "unrelated-alias", status === "running"
        ? { status: "running", input: { id: "cand_1" }, metadata: { ...installMeta, install: { name, source: "claude-marketplace" } }, time: { start: 1 } }
        : { status: "error", input: { id: "cand_1" }, error: "The user declined this tool call", metadata: { ...installMeta, install: { name, source: "claude-marketplace" } }, time: { start: 1, end: 2 } }, display("install")),
    ],
  })
  const waiting = mk("w", "running", "Supabase")
  const declined = mk("d", "error", "Figma 读取")
  const rowsOf = (one: ReturnType<typeof mk>, prompt: string) =>
    projectTimelineRows({
      messages: [one.u, one.a] as never,
      partsOf: (id: string) => (id === one.u.id ? [text("tu", one.u.id, prompt)] : id === one.a.id ? one.parts : []) as never,
      status: one === waiting ? "busy" : "idle",
    })
  return [...rowsOf(waiting, "帮我装一个能管理 Supabase 的插件。"), ...rowsOf(declined, "帮我装一个能读 Figma 设计稿的插件。")]
}

const approvalRequest: PermissionV2Request = {
  id: "per_visual_1",
  sessionID: "ses_1",
  fingerprint: "a".repeat(64),
  subject: { kind: "agent", id: "build" },
  action: "bash",
  resources: ["bun run build && bun run preview"],
  scope: { kind: "session", sessionID: "ses_1" },
  expiresAt: (() => {
    const due = new Date()
    due.setHours(due.getHours() + 3, 30, 0, 0)
    return due.getTime()
  })(),
  save: ["bun *"],
  metadata: {
    codepuppyRisk: { level: "medium", kind: "command", reason: "codepuppy.permission.riskMedium", source: "classifier" },
  },
} as unknown as PermissionV2Request

const projects = { store: { projects: [], ready: true, error: false }, reload: async () => {}, createSession: async () => undefined, startChat: async () => undefined, sdk: () => undefined, renameSession: async () => false, shareSession: async () => undefined, deleteSession: async () => false, copySession: async () => undefined }
const modelContract = {
  list: async () => [],
  current: async () => ({ providerID: catalog.platformProvider.id, id: catalog.platformModels[0]!.id }),
  switch: async () => {},
}

/** 静态外壳占位:顶栏 + 窄轨 + 工作面(+ 可选侧栏),只用来核对页面的位置、留白与圆角。 */
function Chrome(props: { title: string; sidebar?: boolean; side?: JSX.Element; children?: JSX.Element }) {
  return (
    // `ui-root`:生产外壳根(design-system/spatial/app-shell.tsx)同款作用域 —— 设计系统的按钮重置与令牌在它下面生效。
    <div class="ui-root pv-root" data-sidebar={props.sidebar ? "open" : undefined}>
      <div class="pv-topbar">
        <span class="pv-lights">
          <i />
          <i />
          <i />
        </span>
        <b>{props.title}</b>
      </div>
      <div class="pv-rail" />
      <div class="pv-box">
        {props.side ?? (props.sidebar && <aside class="pv-side" />)}
        <div class="pv-main">{props.children}</div>
      </div>
    </div>
  )
}

function Session(): JSX.Element {
  const [sid] = createSignal("ses_1")
  const [dir] = createSignal("/Users/me/orbit-web")
  const rows = scene === "install-card" ? installRows() : scene === "turn-files" ? turnFilesRows() : sessionRows()
  return (
    <Chrome title={scene === "install-card" ? "新对话" : "orbit-web / 把定价表改成从配置读取"} sidebar>
      <div class="pv-thread">
        <SessionTimelineView
          rows={rows}
          ready={true}
          epoch="sidecar /tmp ses_visual"
          emptyTitle="整理架构说明"
          history={{ more: false, loading: false }}
          onLoadOlder={() => Promise.resolve()}
          turnWait={scene === "session" ? "approval" : undefined}
          intents={{}}
          displayNames={{ agent: (a) => a, model: (_p, m) => (m === "deepseek-reasoner" ? "DeepSeek Reasoner" : m) }}
        />
      </div>
      <div class="pv-dock">
        <CodePuppyComposerRuntime mode="session" projects={projects as never} directory={dir} sessionID={sid} command={{ options: [], trigger: () => {} } as never} modelContract={modelContract as never} />
      </div>
      {scene === "session" && params.get("panel") !== "0" && <PermissionDialog request={approvalRequest} onSubmit={() => new Promise(() => {})} saveToolPolicy={async () => ({ ok: true })} />}
    </Chrome>
  )
}

// U09:会话页停靠区堆满待处理卡片。外壳类名与层级照 session-workspace-shell.tsx / session-composer-dock.tsx
// (.a-swk-root › .a-swk-main › 时间线 + .a-swk-composer-dock › .a-swk-composer-host › .a-swk-dock ›
// [.a-swk-dock-pending › 卡片, 输入框, 免责小字]);那份层级由 session-mounted-slots.cases.ts 在真 dock 里钉住。
function CrowdedDock(): JSX.Element {
  const [sid] = createSignal("ses_1")
  const [dir] = createSignal("/Users/me/orbit-web")
  const count = Number(params.get("queued") ?? "12")
  const queued = Array.from({ length: count }, (_, i) => ({
    id: `inb_${i}`,
    text: `第 ${i + 1} 条排队的后续输入:跑完测试再把定价表改成从配置读取`,
    delivery: "queue" as const,
    created: 1_764_000_000_000 + i,
  }))
  const subagents = ["检查依赖", "整理测试", "核对文案"].map((title, i) => ({
    id: `sub_${i}`,
    title,
    agent: "explore",
    status: "running" as const,
  }))
  return (
    <Chrome title="orbit-web / 把定价表改成从配置读取" sidebar>
      <div class="a-swk-root">
        <main class="a-swk-main">
          <section class="a-swk-timeline-host" data-codepuppy-session-timeline-host>
            <SessionTimelineView
              rows={sessionRows()}
              ready={true}
              epoch="sidecar /tmp ses_visual"
              emptyTitle="整理架构说明"
              history={{ more: false, loading: false }}
              onLoadOlder={() => Promise.resolve()}
              intents={{}}
              displayNames={{ agent: (a) => a, model: (_p, m) => m }}
            />
          </section>
          <section class="a-swk-composer-dock" data-codepuppy-session-composer-dock>
            <div class="a-swk-composer-host">
              <div class="a-swk-dock" data-codepuppy-session-dock>
                <div class="a-swk-dock-pending" data-codepuppy-session-pending>
                  <SessionDock subagents={subagents} queued={queued} />
                </div>
                <CodePuppyComposerRuntime mode="session" projects={projects as never} directory={dir} sessionID={sid} command={{ options: [], trigger: () => {} } as never} modelContract={modelContract as never} />
                <p class="a-swk-ai-disclaimer">{t("codepuppy.session.aiDisclaimer")}</p>
              </div>
            </div>
          </section>
        </main>
      </div>
    </Chrome>
  )
}

function Page(): JSX.Element {
  if (scene === "session-crowded") return <CrowdedDock />
  if (scene === "onboarding")
    return (
      <Chrome title="新对话" sidebar>
        <h1 class="pv-hero">我们要处理什么？</h1>
        <CodePuppyOnboarding />
      </Chrome>
    )
  if (scene === "automation") {
    document.body.dataset.codepuppySidebar = "open"
    setAutomationOpen(true)
    return (
      <Chrome title="自动化" sidebar>
        <MemoryRouter root={(p) => <><AutomationsPage />{p.children}</>}>
          <Route path="*" component={() => <div />} />
        </MemoryRouter>
      </Chrome>
    )
  }
  if (scene === "automations-sidebar") {
    // 生产左栏(AutomationsSidebar)放进生产外框,主区是生产 AutomationsPage;只桩任务清单。
    setAutomationOpen(true)
    return (
      <Chrome title="自动化" side={<AutomationsSidebar onSearch={() => {}} />}>
        <MemoryRouter root={(p) => <><AutomationsPage />{p.children}</>}>
          <Route path="*" component={() => <div />} />
        </MemoryRouter>
      </Chrome>
    )
  }
  if (scene === "rich-chart") {
    // #timeline-rich-blocks 的图表块:生产 RichMarkdown(图表外框 + 关键数字 + 图),放进生产外框的对话主区宽度里。
    const chart = '```chart\n{"type":"bar","title":"各地区毛利率","labels":["7 月","8 月","9 月"],"series":[{"name":"华东","values":[39.6,38.9,38.2]},{"name":"华南","values":[39.7,40.1,40.6]},{"name":"华北","values":[39.6,39.8,39.9]},{"name":"西南","values":[41.8,43.6,45.0]}],"unit":"%","max":50}\n```'
    return (
      <Chrome title="季度经营分析报告" sidebar>
        <div class="pv-thread" style={{ padding: "24px", overflow: "auto" }}>
          <div style={{ "max-width": "720px", margin: "0 auto", width: "100%" }}>
            <RichMarkdown text={chart} />
          </div>
        </div>
      </Chrome>
    )
  }
  if (scene === "shell-rail") {
    // 生产窄轨(设计系统 AppShell + 外壳的模式表 + 头像菜单)与顶栏右侧(「问题 N」),生产 CSS;「自动化」带外壳给的个数。
    putProblem({ key: "visual", title: "连接器断开", attention: true })
    const modules = SHELL_MODULES.map((module) => (module.id === "automations" ? { ...module, badge: 1, badgeLabel: "1 个任务上次运行失败" } : module))
    const railApi = { login() {}, logout() {}, openLink() {}, checkUpdates() {}, installUpdate() {}, subscribeUpdater: () => () => {} }
    return (
      <Frame
        modules={modules}
        mode="chat"
        onModeChange={() => {}}
        title={<span>对话</span>}
        topbarRight={<TopbarRight chat={false} activity={() => <ActivityPill onOpenOrigin={() => {}} />} />}
        railFooter={<RailAccountMenu api={railApi} colorScheme={() => "light"} setColorScheme={() => {}} onOpenSettings={() => {}} />}
        pages={{ chat: () => <div />, extensions: () => <div />, automations: () => <div />, settings: () => <div /> }}
      />
    )
  }
  if (scene === "hub-entity-header") {
    // 定制中心详情头(#2018 B3):与 hub-entity-detail.tsx / installed-package-detail.tsx 同一套写法 —— EntityDetailHeader 的
    // meta 里先一句说明(.sum)、再一行元信息(.meta),右侧开关;那份结构由 hub-three-pages.cases.ts 在真详情里钉住,这里只量版式。
    return (
      <Chrome title="定制中心" sidebar>
        <div class="a-ui codepuppy-page codepuppy-ext-page">
          <div class="codepuppy-ext-scroll">
            <div class="codepuppy-ext-center">
              <div class="codepuppy-ext-detail package-detail codepuppy-entity-detail" data-entity-detail="skill">
                <EntityDetailHeader
                  title="office-docs"
                  lead={
                    <span class="codepuppy-ext-dhead-ic">
                      <Icon name="book" size={20} />
                    </span>
                  }
                  badge={
                    <>
                      <span class="ui-badge src">来自 Office 办公套件</span>
                      <StatusIndicator status="success" label="已启用" variant="pill" />
                    </>
                  }
                  meta={
                    <>
                      <span class="sum" data-entity-summary="">读写 Word、Excel、PowerPoint 与 PDF 文档：提取正文与表格、按模板生成报告、批量改格式，并在对话里直接预览结果。</span>
                      <div class="meta">
                        <span>来自扩展包：Office 办公套件</span>
                        <span>调用方式：对话里提到文档时自动使用</span>
                        <span>生效范围：所有项目</span>
                      </div>
                    </>
                  }
                  actions={<Switch ariaLabel="启用" checked onChange={() => {}} />}
                />
              </div>
            </div>
          </div>
        </div>
      </Chrome>
    )
  }
  if (scene === "hub-native") {
    // 定制中心「本机文件」行(#1940):行内结构与 extension-hub.tsx 的 NativeRow 相同 —— 名称 + Tooltip 包着的目录小字,
    // 那份结构由 hub-three-pages.cases.ts 在真 ExtensionHub 里钉住;这里只把它放进生产页面外框与生产 CSS,在真浏览器里量版式。
    const deep = "~/work/clients/acme-corp/monorepo/packages/web-frontend/.claude/skills"
    const rows = [
      { name: "review-pr", directory: deep, desc: "审查拉取请求，按严重程度列出问题和修改建议" },
      { name: "notify-on-finish", directory: ".opencode", desc: "任务结束时发系统通知" },
      { name: "generate-release-notes-from-merged-pull-requests", directory: deep, desc: "把合并的拉取请求整理成发布说明" },
      { name: "release-notes", directory: "~/.config/opencode", desc: "生成发布说明" },
    ]
    return (
      <Chrome title="定制中心" sidebar>
        <div class="a-ui codepuppy-page codepuppy-ext-page">
          <div class="codepuppy-ext-scroll">
            <div class="codepuppy-ext-center">
              <div class="codepuppy-ext-grid" data-group="installed">
                <For each={rows}>
                  {(row) => (
                    <div class="codepuppy-ext-kit" data-native-entry={row.name} data-clickable="">
                      <span class="codepuppy-ext-kit-ic">{row.name[0]!.toUpperCase()}</span>
                      <div class="codepuppy-ext-kit-body">
                        <div class="codepuppy-ext-kit-ttl">
                          <b data-native-name="">{row.name}</b>
                          <Tooltip label={`${row.directory}/${row.name}/SKILL.md`}>
                            <span class="codepuppy-ext-st" data-native-directory="">{row.directory}</span>
                          </Tooltip>
                        </div>
                        <div class="codepuppy-ext-kit-desc">{row.desc}</div>
                      </div>
                    </div>
                  )}
                </For>
              </div>
            </div>
          </div>
        </div>
      </Chrome>
    )
  }
  if (scene === "settings") {
    document.body.dataset.codepuppySidebar = "open"
    // 设置页读写只经注入的 store(生产里是 window 级串行协调器);这里给它一份默认值权威。
    let value = structuredClone(CODEPUPPY_SETTINGS_DEFAULTS)
    let revision = 0
    const store = createSettingsStore({
      read: async () => ({ ok: true, value, revision: `s${revision}` }),
      update: async (change) => ((value = change(value)), { value, revision: `s${++revision}` }),
      repair: async () => ({ value, revision: `s${++revision}` }),
      subscribe: () => () => {},
    })
    return (
      <Chrome title="设置" sidebar>
        <SettingsPage section="general" store={store} />
      </Chrome>
    )
  }
  return <Session />
}

render(() => <Page />, document.getElementById("root")!)
;(window as unknown as { __harnessReady: boolean }).__harnessReady = true
