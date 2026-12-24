// DESIGN-desktop-ux-standardization §4.6(U-06)冻结的五个前后端领域接口的数据形状。main 持有数据与凭据,
// preload 转口,renderer 只经 `renderer/services/` 消费。类型只在这里定义一次(engineering-standards:契约不复制)。
// `Status` 的唯一定义在设计系统横切契约(§4.1),这里只做类型导入,运行时零依赖。
import type { Status } from "../renderer/design-system/contracts"

export type { Status }

// ── activity ──────────────────────────────────────────────────────────────
export type ActivityKind = "cloud-run" | "artifact-download" | "runtime-download" | "mcp-task"
export type ActivityItem = {
  id: string
  kind: ActivityKind
  title: string
  status: Status
  progress?: { done: number; total?: number; unit: "bytes" | "steps" }
  origin?: { directory: string; sessionID?: string }
  cancellable: boolean
  startedAt: number
  updatedAt: number
  error?: string
  /** 进行中时这一项自己报的当前状态(连接器任务的 statusMessage);不编造阶段,没报就没有。 */
  detail?: string
  /** 这一项来自哪个连接器 / 本机组件(MCP 服务名、运行环境 id);活动行据它挑现成的品牌标记,认不出就用种类图标。 */
  source?: string
}
export type ActivitySnapshot = { revision: number; items: ActivityItem[] }
export type ActivityDelta = { revision: number; upserts: ActivityItem[]; removed: string[] }
export type ActivityCancelResult = { ok: true } | { ok: false; code: "not-found" | "not-cancellable" | "failed"; message?: string }

// ── account ───────────────────────────────────────────────────────────────
/** 一笔花费花在哪类事上(由账本事实的 action_id 归类;平台账本不带模型名)。归不了类的记 `other`。 */
export type SpendSource = "chat" | "web" | "vision" | "generate" | "decide" | "other"
/** `spendBySource`:当日花费按来源拆开(分),各项之和 = `spendFen`;没花的来源不出现。 */
export type DailyUsageDay = { date: string; tokens: number; spendFen: number; spendBySource: Partial<Record<SpendSource, number>> }

// ── memory ────────────────────────────────────────────────────────────────
export type MemoryScope = { kind: "project"; projectKey: string } | { kind: "user-private" } | { kind: "unassigned" }
export type MemoryItem = {
  id: string
  title: string
  scope: MemoryScope
  revision: string
  relPath: string
  updatedAt: number
  state: "active" | "candidate"
}
export type MemoryError = { ok: false; code: "not-found" | "conflict" | "invalid" | "io"; message: string }
export type MemoryReadResult = { ok: true; item: MemoryItem; body: string } | MemoryError
export type MemoryUpsertInput = { id?: string; title: string; body: string; scope: MemoryScope; baseRevision?: string }
export type MemoryItemResult = { ok: true; item: MemoryItem } | MemoryError
export type MemoryDeleteResult = { ok: true; deleted: string[] } | MemoryError

// ── sessionInspector ──────────────────────────────────────────────────────
/** `tokens` 是粗估(shared/token-estimate.ts),给人看大小用;连接器(`mcp`)的工具定义量不出大小,没有 `tokens`。 */
export type ContextSource = { kind: "instruction" | "skill" | "mcp" | "memory"; id: string; label: string; tokens?: number }
/**
 * 已用分四类:规则与记忆(注入的规则文件 + 长期记忆)、技能(这次会话真带进来的技能正文)、文件与工具结果(工具结果 + 附上的
 * 文本文件,#2000)、对话(其余:消息、系统提示、工具定义)。
 */
export type ContextGroups = { rules: number; skills: number; files: number; conversation: number }
export type SessionRef = { directory: string; sessionID: string }
/** 输入框圆环的水位(#2000 F6):切会话时读,只读到最近一次报了用量的回复。 */
export type ContextMeterResult =
  | { ok: true; usedTokens: number; windowTokens: number | null }
  | { ok: false; code: "not-found" | "unavailable"; message: string }
/** 上下文弹层的分项(#2000):只在打开弹层时读。 */
export type ContextBreakdownResult =
  | { ok: true; sources: ContextSource[]; groups: ContextGroups; usedTokens: number; windowTokens: number | null }
  | { ok: false; code: "not-found" | "unavailable"; message: string }
export type SessionStatsResult =
  | {
      ok: true
      messages: number
      userTurns: number
      toolCalls: number
      tokens: { input: number; output: number; cacheRead: number }
      startedAt: number
      updatedAt: number
    }
  | { ok: false; code: "not-found"; message: string }
export type SessionExportFormat = "markdown" | "json"
/** `savedInWorkspace`:存进了会话工作区时它的工作区相对路径(main 判定;文件页签据此刷新)。 */
export type SessionExportResult =
  | { ok: true; savedTo: string; savedInWorkspace?: { relPath: string } }
  | { ok: false; code: "cancelled" | "not-found" | "io"; message?: string }

// ── storage usage ─────────────────────────────────────────────────────────
/** 本机存储的四类:会话记录、扩展与组件、缓存、备份。只有聚合字节,没有路径。 */
export type StorageUsageCategory = "sessions" | "extensions" | "cache" | "backups"
export type StorageUsage = { total: number; categories: Array<{ id: StorageUsageCategory; bytes: number }> }

// ── runtimes ──────────────────────────────────────────────────────────────
export type RuntimeId = "libreoffice" | "sensevoice" | "cli" | "wsl"
export type RuntimeAction = "install" | "update" | "repair" | "open-settings"
export type RuntimeStatus = {
  id: RuntimeId
  state: "ready" | "missing" | "installing" | "error" | "unsupported"
  version?: string
  /** 组件包的大小(字节,来自钉版清单);没有钉版文件的组件(命令行工具、WSL)没有。 */
  bytes?: number
  detail?: string
  progress?: { done: number; total?: number }
  actions: RuntimeAction[]
}
/** `cancelled` = 用户主动取消了这一次下载,不是失败(§4.16,`#1974`)。 */
export type RuntimeInstallResult =
  | { ok: true }
  | { ok: false; code: "unsupported" | "busy" | "failed"; message?: string }
  | { ok: false; code: "cancelled" }
export const RUNTIME_IDS: readonly RuntimeId[] = ["libreoffice", "sensevoice", "cli", "wsl"]

/** 记忆的项目归属键(规则唯一住在 memory-context.ts,ext 读渲染文件用同一个函数)。 */
export { memoryProjectKey } from "../../../ext/host/shared/memory-context"
