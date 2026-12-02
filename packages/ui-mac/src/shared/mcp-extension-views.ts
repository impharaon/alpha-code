import type { McpViewState } from "./mcp-app"

// MCP 2026 spec 体验约定 / design §4.9: pure view-models for the three UI increments.
// Copy is plain user language; no protocol or security terms reach the user.

export type SkillConsentItem = { name: string; description?: string }
export type SkillChange = { kind: "added" | "changed" | "removed"; text: string }
export type SkillConsentBarInput =
  | { kind: "first"; serverName: string; skills: SkillConsentItem[] }
  | { kind: "updated"; serverName: string; skill: SkillConsentItem; changes: SkillChange[]; rootText?: { current: string; previous?: string }; expanded: boolean }
export type SkillConsentBarView = {
  title: string
  items: SkillConsentItem[]
  primary: { label: string; decision: "allow" }
  secondary: { label: string; decision: "not-now" }
  toggle?: { label: string; expanded: boolean }
  changes?: { label: string; text: string }[]
  rootText?: string
}

const CHANGE_LABEL: Record<SkillChange["kind"], string> = { added: "新增", changed: "调整", removed: "移除" }

export function skillConsentBarView(input: SkillConsentBarInput): SkillConsentBarView {
  const secondary = { label: "暂不使用", decision: "not-now" as const }
  if (input.kind === "first") {
    return { title: `允许使用来自「${input.serverName}」的 ${input.skills.length} 项技能？`, items: input.skills, primary: { label: "允许", decision: "allow" }, secondary }
  }
  // The update bar is collapsed by default; "允许更新" is always one click and never requires viewing changes first.
  return {
    title: `「${input.skill.name}」内容已更新，需重新允许`,
    items: [input.skill],
    primary: { label: "允许更新", decision: "allow" },
    secondary,
    toggle: { label: input.expanded ? "收起改动" : "查看改动", expanded: input.expanded },
    ...(input.expanded ? {
      changes: input.changes.map((change) => ({ label: CHANGE_LABEL[change.kind], text: change.text })),
      ...(input.rootText ? { rootText: input.rootText.current } : {}),
    } : {}),
  }
}

export type McpTaskCardInput = {
  status: "working" | "input_required" | "completed" | "failed" | "cancelled"
  statusMessage?: string
  cancelRequested: boolean
  transport: "connected" | "reconnecting" | "needs-auth"
  progress?: { completed: number; total: number }
  resultSummary?: string
  artifacts?: { name: string; uri: string }[]
}
export type McpTaskCardView = {
  label: string
  detail?: string
  /** 0..100 when the server reported real units; undefined means indeterminate. */
  percent?: number
  busy: boolean
  cancel?: { label: string; disabled: boolean }
  resultSummary?: string
  artifacts?: { name: string; uri: string }[]
}

/** Only real, finite progress with total > 0 and 0 ≤ completed ≤ total becomes a percentage. */
export function mcpTaskPercent(progress: McpTaskCardInput["progress"]): number | undefined {
  if (!progress) return undefined
  const { completed, total } = progress
  if (!Number.isFinite(completed) || !Number.isFinite(total) || total <= 0 || completed < 0 || completed > total) return undefined
  return Math.floor((completed / total) * 100)
}

export function mcpTaskCardView(input: McpTaskCardInput): McpTaskCardView {
  if (input.status === "completed") return { label: "已完成", busy: false, resultSummary: input.resultSummary, artifacts: input.artifacts }
  if (input.status === "failed") return { label: "未能完成", detail: input.statusMessage, busy: false }
  if (input.status === "cancelled") return { label: "已取消", busy: false }
  const percent = mcpTaskPercent(input.progress)
  const label = input.cancelRequested ? "正在取消…"
    : input.status === "input_required" ? "等待你补充信息"
      : input.transport === "reconnecting" ? "正在重新连接…"
        : input.transport === "needs-auth" ? "需要重新登录该服务"
          : percent === undefined ? "正在后台处理…" : `进度 ${percent}%`
  return {
    label,
    detail: input.statusMessage,
    percent,
    busy: true,
    // Cancel stays visible but disabled until the server reports a final state.
    cancel: { label: input.cancelRequested ? "正在取消…" : "取消", disabled: input.cancelRequested },
  }
}

export type McpAppRailView = {
  title: string
  serverName: string
  open: boolean
  notice?: { text: string; actions: { label: string; action: "dismiss-notice" | "close" }[] }
}

const NOTICE_TEXT: Record<NonNullable<McpViewState["notice"]>["reason"], string> = {
  "external-link-blocked": "已阻止打开外部链接",
  "request-denied": "已阻止该视图访问未允许的地址",
}

/** The notice never echoes the blocked address (it can carry private query parameters). */
export function mcpAppRailView(view: McpViewState): McpAppRailView {
  return {
    title: view.title,
    serverName: view.serverName,
    open: view.status === "open",
    ...(view.notice ? { notice: { text: NOTICE_TEXT[view.notice.reason], actions: [{ label: "知道了", action: "dismiss-notice" }, { label: "关闭视图", action: "close" }] } } : {}),
  }
}
