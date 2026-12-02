import type { McpViewState } from "./mcp-app"

// MCP 2026 spec 体验约定 / design §4.9: pure view-models for the three UI increments.
// Copy is plain user language (dictionary keys under `codepuppy.mcp.*`); no protocol or security terms reach the user.

export type McpTextKey =
  | "codepuppy.mcp.consent.titleOne" | "codepuppy.mcp.consent.titleMany" | "codepuppy.mcp.consent.titleUpdated"
  | "codepuppy.mcp.consent.allow" | "codepuppy.mcp.consent.allowUpdate" | "codepuppy.mcp.consent.notNow"
  | "codepuppy.mcp.consent.showChanges" | "codepuppy.mcp.consent.hideChanges"
  | "codepuppy.mcp.consent.changeAdded" | "codepuppy.mcp.consent.changeChanged" | "codepuppy.mcp.consent.changeRemoved"
  | "codepuppy.mcp.task.done" | "codepuppy.mcp.task.failed" | "codepuppy.mcp.task.cancelled" | "codepuppy.mcp.task.cancelling"
  | "codepuppy.mcp.task.needsInput" | "codepuppy.mcp.task.reconnecting" | "codepuppy.mcp.task.needsSignIn"
  | "codepuppy.mcp.task.working" | "codepuppy.mcp.task.progress" | "codepuppy.mcp.task.cancel"
  | "codepuppy.mcp.rail.closeView" | "codepuppy.mcp.rail.gotIt" | "codepuppy.mcp.rail.linkBlocked" | "codepuppy.mcp.rail.requestBlocked"
/** The renderer passes its `t`; the view-models stay pure and locale-agnostic. */
export type McpText = (key: McpTextKey, params?: Record<string, string | number>) => string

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

const CHANGE_LABEL: Record<SkillChange["kind"], McpTextKey> = {
  added: "codepuppy.mcp.consent.changeAdded",
  changed: "codepuppy.mcp.consent.changeChanged",
  removed: "codepuppy.mcp.consent.changeRemoved",
}

export function skillConsentBarView(input: SkillConsentBarInput, text: McpText): SkillConsentBarView {
  const secondary = { label: text("codepuppy.mcp.consent.notNow"), decision: "not-now" as const }
  if (input.kind === "first") {
    const title = input.skills.length === 1
      ? text("codepuppy.mcp.consent.titleOne", { server: input.serverName })
      : text("codepuppy.mcp.consent.titleMany", { server: input.serverName, count: input.skills.length })
    return { title, items: input.skills, primary: { label: text("codepuppy.mcp.consent.allow"), decision: "allow" }, secondary }
  }
  // The update bar is collapsed by default; "Allow update" is always one click and never requires viewing changes first.
  return {
    title: text("codepuppy.mcp.consent.titleUpdated", { skill: input.skill.name }),
    items: [input.skill],
    primary: { label: text("codepuppy.mcp.consent.allowUpdate"), decision: "allow" },
    secondary,
    toggle: { label: text(input.expanded ? "codepuppy.mcp.consent.hideChanges" : "codepuppy.mcp.consent.showChanges"), expanded: input.expanded },
    ...(input.expanded ? {
      changes: input.changes.map((change) => ({ label: text(CHANGE_LABEL[change.kind]), text: change.text })),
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

export function mcpTaskCardView(input: McpTaskCardInput, text: McpText): McpTaskCardView {
  if (input.status === "completed") return { label: text("codepuppy.mcp.task.done"), busy: false, resultSummary: input.resultSummary, artifacts: input.artifacts }
  if (input.status === "failed") return { label: text("codepuppy.mcp.task.failed"), detail: input.statusMessage, busy: false }
  if (input.status === "cancelled") return { label: text("codepuppy.mcp.task.cancelled"), busy: false }
  const percent = mcpTaskPercent(input.progress)
  const label = input.cancelRequested ? text("codepuppy.mcp.task.cancelling")
    : input.status === "input_required" ? text("codepuppy.mcp.task.needsInput")
      : input.transport === "reconnecting" ? text("codepuppy.mcp.task.reconnecting")
        : input.transport === "needs-auth" ? text("codepuppy.mcp.task.needsSignIn")
          : percent === undefined ? text("codepuppy.mcp.task.working") : text("codepuppy.mcp.task.progress", { percent })
  return {
    label,
    detail: input.statusMessage,
    percent,
    busy: true,
    // Cancel stays visible but disabled until the server reports a final state.
    cancel: { label: text(input.cancelRequested ? "codepuppy.mcp.task.cancelling" : "codepuppy.mcp.task.cancel"), disabled: input.cancelRequested },
  }
}

export type McpAppRailView = {
  title: string
  serverName: string
  open: boolean
  notice?: { text: string; actions: { label: string; action: "dismiss-notice" | "close" }[] }
}

const NOTICE_TEXT: Record<NonNullable<McpViewState["notice"]>["reason"], McpTextKey> = {
  "external-link-blocked": "codepuppy.mcp.rail.linkBlocked",
  "request-denied": "codepuppy.mcp.rail.requestBlocked",
}

/** The notice never echoes the blocked address (it can carry private query parameters). */
export function mcpAppRailView(view: McpViewState, text: McpText): McpAppRailView {
  return {
    title: view.title,
    serverName: view.serverName,
    open: view.status === "open",
    ...(view.notice ? { notice: { text: text(NOTICE_TEXT[view.notice.reason]), actions: [{ label: text("codepuppy.mcp.rail.gotIt"), action: "dismiss-notice" }, { label: text("codepuppy.mcp.rail.closeView"), action: "close" }] } } : {}),
  }
}

/** One remote skill waiting for the user's decision, as main lists it for the connector row (design §4.9 `#mcp-skill-consent`). */
export type McpSkillConsentItem = {
  ref: import("@opencode/util/codepuppy-skill-consent").RemoteSkillRef
  serverName: string
  name: string
  description: string
  /** `changed`: an approval was revoked because the content changed; the update bar applies. */
  state: "unapproved" | "changed"
  revision: number
  /** Absent for a dynamic skill whose root has not been read yet; preview prepares it. */
  contentSha256?: string
}
export type McpSkillConsentAction =
  | { action: "preview"; ref: McpSkillConsentItem["ref"] }
  | { action: "decide"; ref: McpSkillConsentItem["ref"]; expectedSha256: string; expectedRevision: number; decision: "allow" | "not-now" }
