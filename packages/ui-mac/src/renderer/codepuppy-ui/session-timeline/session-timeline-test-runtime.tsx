// REQ-125 C5/C6 — 组件测试运行时:以受控 signals 驱动 SessionTimelineView(呈现层合同的真实挂载)。
// 数据绑定层(CodePuppySessionTimeline)依赖 useServerSync,组件测试不伪造其 provider;
// 行投影 → 视图的组合正确性由 cases 直接用 projectTimelineRows 产 rows 覆盖。
// C6:intents 可开关(记录调用),覆盖「handler 缺席 → 行降级纯展示」的 fail-closed 合同。
import { createSignal } from "solid-js"
import { render } from "solid-js/web"
import {
  bindFileSizes,
  type TimelineEditUserMessageIntent,
  type TimelineFocusArtifactIntent,
  type TimelineOpenFileIntent,
} from "./cards/timeline-intents"
import type { McpTaskOwner, McpTaskView } from "@opencode/util/codepuppy-mcp-runtime"
import type { McpViewToolData } from "../../../shared/mcp-app"
import type { SafeIcon } from "../../../shared/mcp-safe-icons"
import type { TimelineRow, TimelineTurnWait } from "./timeline-model"
import { SessionTimelineView, type SessionTimelineHistory } from "./session-timeline-view"

const initialEpoch = "sidecar /tmp/workspace ses_harness"

const [rows, setRows] = createSignal<TimelineRow[]>([])
const [ready, setReady] = createSignal(true)
const [history, setHistory] = createSignal<SessionTimelineHistory>({ more: false, loading: false })
const [epoch, setEpoch] = createSignal(initialEpoch)
const [settleTimeoutMs, setSettleTimeoutMs] = createSignal<number | undefined>(undefined)
const [intentsEnabled, setIntentsEnabled] = createSignal(false)
// `#1399`:活跃回合「在等你」(审批 / 提问)—— 生产里由 dock 发布、workspace 持信号供给时间线。
const [turnWait, setTurnWait] = createSignal<TimelineTurnWait | undefined>(undefined)
// `#1886`:MCP 后台任务(按工具调用)与工具声明的交互视图(按 服务/工具)。
const [mcpTasks, setMcpTasks] = createSignal(new Map<string, McpTaskView>())
let mcpViews = new Map<string, { serverKey: string; resourceUri: `ui://${string}` }>()
let mcpIcons = new Map<string, SafeIcon>()
// 本轮产出文件卡的大小:undefined = 宿主没接查询;表里没有的路径 = 文件已不在。gate 给了就等它放行再回答。
// 走生产同一个绑定(bindFileSizes),桩只替 main 的批量 stat。
let fileSizes: { sizes: Record<string, number>; gate?: Promise<void> } | undefined
const statCalls: string[][] = []

let loadOlderCalls = 0
let pendingMode = false
// `#1588` AC2:true = onLoadOlder 拒绝(往上翻加载失败)。
let rejectMode = false
let pendingResolvers: Array<() => void> = []
const intentLog: {
  focusArtifact: TimelineFocusArtifactIntent[]
  openSession: string[]
  openFile: TimelineOpenFileIntent[]
  /** `#1922` / `#1921`:在右栏预览里打开工作区文件。 */
  openWorkspaceFile: TimelineOpenFileIntent[]
  continueTurn: number
  editUserMessage: TimelineEditUserMessageIntent[]
  /** `#1588` AC3:回合错误卡的出路被点了几次(按入口名)。 */
  turnErrorExits: string[]
  /** `#1886`:取消的后台任务与打开的交互视图。 */
  mcpCancel: McpTaskOwner[]
  mcpOpen: { serverKey: string; callID: string; tool: McpViewToolData }[]
  mcpUpdate: { callID: string; tool: McpViewToolData }[]
} = {
  focusArtifact: [],
  openSession: [],
  openFile: [],
  openWorkspaceFile: [],
  continueTurn: 0,
  editUserMessage: [],
  turnErrorExits: [],
  mcpCancel: [],
  mcpOpen: [],
  mcpUpdate: [],
}

// 稳定对象 + 反应式 getter:开关翻转时,卡片内 <Show when={intents.x}> 立即重估
// (与生产合同一致 —— handler 缺席即降级纯展示)。
const harnessIntents = {
  get mcpTask() {
    return intentsEnabled() ? (callID: string) => mcpTasks().get(callID) : undefined
  },
  get cancelMcpTask() {
    return intentsEnabled() ? (task: McpTaskView) => void intentLog.mcpCancel.push(task.owner) : undefined
  },
  get mcpToolIcon() {
    return intentsEnabled() ? async (server: string, tool: string) => mcpIcons.get(`${server}/${tool}`) : undefined
  },
  get mcpView() {
    return intentsEnabled()
      ? {
          target: async (server: string, tool: string) => mcpViews.get(`${server}/${tool}`),
          open: (target: { serverKey: string }, callID: string, tool: McpViewToolData) => void intentLog.mcpOpen.push({ serverKey: target.serverKey, callID, tool }),
          update: (callID: string, tool: McpViewToolData) => void intentLog.mcpUpdate.push({ callID, tool }),
        }
      : undefined
  },
  get focusArtifact() {
    return intentsEnabled() ? (intent: TimelineFocusArtifactIntent) => intentLog.focusArtifact.push(intent) : undefined
  },
  get openSession() {
    return intentsEnabled() ? (sessionID: string) => intentLog.openSession.push(sessionID) : undefined
  },
  get openFile() {
    return intentsEnabled() ? (intent: TimelineOpenFileIntent) => intentLog.openFile.push(intent) : undefined
  },
  get fileSizes() {
    const current = fileSizes
    if (!intentsEnabled() || !current) return undefined
    return bindFileSizes("/tmp/workspace", async (_directory, relPaths) => {
      statCalls.push(relPaths)
      await current.gate
      return relPaths.map((path) => (path in current.sizes ? { ok: true as const, size: current.sizes[path]! } : { ok: false as const, code: "not-found" as const }))
    })
  },
  get openWorkspaceFile() {
    return intentsEnabled() ? (intent: TimelineOpenFileIntent) => void intentLog.openWorkspaceFile.push(intent) : undefined
  },
  get continueTurn() {
    return intentsEnabled()
      ? () => {
          intentLog.continueTurn += 1
        }
      : undefined
  },
  get editUserMessage() {
    return intentsEnabled()
      ? (intent: TimelineEditUserMessageIntent) => {
          intentLog.editUserMessage.push(intent)
        }
      : undefined
  },
  // REQ-236 #1552:生图卡的项目目录(与生产绑定同一货币:会话身份的 directory)。
  get cloudDirectory() {
    return intentsEnabled() ? "/tmp/workspace" : undefined
  },
  get recharge() {
    return intentsEnabled() ? () => void intentLog.turnErrorExits.push("recharge") : undefined
  },
  get enableOverflow() {
    return intentsEnabled() ? () => void intentLog.turnErrorExits.push("overflow") : undefined
  },
  get signIn() {
    return intentsEnabled() ? () => void intentLog.turnErrorExits.push("signIn") : undefined
  },
  get openSettings() {
    return intentsEnabled() ? () => void intentLog.turnErrorExits.push("openSettings") : undefined
  },
  get newSession() {
    return intentsEnabled() ? () => void intentLog.turnErrorExits.push("newSession") : undefined
  },
  get chooseModel() {
    return intentsEnabled() ? () => void intentLog.turnErrorExits.push("chooseModel") : undefined
  },
}

export { render }

export function SessionTimelineHarness() {
  return (
    <SessionTimelineView
      rows={rows()}
      ready={ready()}
      epoch={epoch()}
      emptyTitle="整理架构说明"
      history={history()}
      onLoadOlder={() => {
        loadOlderCalls += 1
        if (rejectMode) return Promise.reject(new Error("load older failed"))
        if (!pendingMode) return Promise.resolve()
        return new Promise<void>((resolve) => pendingResolvers.push(resolve))
      }}
      settleTimeoutMs={settleTimeoutMs()}
      turnWait={turnWait()}
      intents={harnessIntents}
      displayNames={{
        // `#1588` AC5:与生产绑定一致 —— 照写原名(第一方模式由视图映射成档名)。
        agent: (agent) => agent,
        model: (_providerID, modelID) => (modelID === "deepseek-reasoner" ? "DeepSeek Reasoner" : modelID),
      }}
    />
  )
}

/** settling 生命周期上限的测试注入(undefined = 生产默认)。 */
export function setSettleTimeout(next: number | undefined) {
  setSettleTimeoutMs(next)
}

export function setTimelineIntentsEnabled(next: boolean) {
  setIntentsEnabled(next)
}

/** `#1886`:按工具调用 ID 供给后台任务。 */
export function setTimelineMcpTasks(next: McpTaskView[]) {
  setMcpTasks(new Map(next.map((task) => [task.owner.toolCallID, task] as const)))
}

/** `#1886` r6:按「服务/工具」给出已校验的图标(AC-06)。 */
export function setTimelineMcpIcons(next: Record<string, SafeIcon>) {
  mcpIcons = new Map(Object.entries(next))
}

/** `#1886`:按「服务/工具」声明交互视图。 */
export function setTimelineMcpViews(next: Record<string, { serverKey: string; resourceUri: `ui://${string}` }>) {
  mcpViews = new Map(Object.entries(next))
}

/** 本轮产出文件卡的大小查询(见 fileSizes);在 setTimelineIntentsEnabled 之前设好。 */
export function setTimelineFileSizes(next: { sizes: Record<string, number>; gate?: Promise<void> } | undefined) {
  fileSizes = next
}

/** 本轮产出卡向 main 批量 stat 过的相对路径(每次一组)。 */
export function getStatCalls() {
  return statCalls
}

export function getIntentLog() {
  return intentLog
}

/** true = onLoadOlder 挂起不 resolve(模拟慢加载),用 resolvePendingLoads 手动放行。 */
export function setLoadOlderPending(next: boolean) {
  pendingMode = next
}

/** `#1588` AC2:true = onLoadOlder 拒绝。 */
export function setLoadOlderRejecting(next: boolean) {
  rejectMode = next
}

export function resolvePendingLoads() {
  pendingResolvers.splice(0).forEach((resolve) => resolve())
}

export function setTimelineTurnWait(next: TimelineTurnWait | undefined) {
  setTurnWait(next)
}

export function setTimelineRows(next: TimelineRow[]) {
  setRows(next)
}

export function setTimelineReady(next: boolean) {
  setReady(next)
}

export function setTimelineHistory(next: SessionTimelineHistory) {
  setHistory(next)
}

export function setTimelineEpoch(next: string) {
  setEpoch(next)
}

export function getLoadOlderCalls() {
  return loadOlderCalls
}

export function resetTimelineHarness() {
  setRows([])
  setReady(true)
  setHistory({ more: false, loading: false })
  setEpoch(initialEpoch)
  setSettleTimeoutMs(undefined)
  setIntentsEnabled(false)
  setTurnWait(undefined)
  loadOlderCalls = 0
  pendingMode = false
  rejectMode = false
  intentLog.turnErrorExits.length = 0
  intentLog.mcpCancel.length = 0
  intentLog.mcpOpen.length = 0
  intentLog.mcpUpdate.length = 0
  setMcpTasks(new Map())
  mcpViews = new Map()
  mcpIcons = new Map()
  fileSizes = undefined
  statCalls.length = 0
  intentLog.focusArtifact.length = 0
  intentLog.openSession.length = 0
  intentLog.openFile.length = 0
  intentLog.openWorkspaceFile.length = 0
  intentLog.continueTurn = 0
  intentLog.editUserMessage.length = 0
  resolvePendingLoads()
}
