// 唯一动态预览的来源与历史(DESIGN-desktop-ux-standardization §4.2,ADR-058 决定 1)。
//
// 历史只存「能重新打开的来源描述」,不存原生视图编号、绝对路径、令牌或主机地址;后退/前进是重新解析
// 并授权后打开,不是复用旧视图。打开新来源:截掉前进段、追加并移到末尾;与当前来源相同则原地不动。
// 不设条数或期限上限。
import type { McpViewOwner, McpViewToolData } from "../../../shared/mcp-app"
import type { CloudArtifactMeta } from "../../../preload/types"
import type { ArtifactDescriptor } from "../../../shared/cloud-artifact-descriptor"

export type WorkspaceIdentity = { serverKey: string; directory: string }

export type PreviewSource =
  | { kind: "WorkspaceFile"; workspace: WorkspaceIdentity; relPath: string }
  /** `cloudMeta`:还没落盘时重下要的清单条目 —— 云端独有的项是平台条目,本地清单里「未落盘」的项是它的描述符(`#1967`)。 */
  | { kind: "RunArtifact"; workspace: WorkspaceIdentity; runId: string; artifactId: string; cloudMeta?: CloudArtifactMeta | ArtifactDescriptor }
  | { kind: "McpAppDescriptor"; owner: McpViewOwner; resourceUri: `ui://${string}`; tool?: McpViewToolData }
  | {
      kind: "RichBlockSnapshot"
      workspace: WorkspaceIdentity
      sessionID: string
      messageID: string
      blockKey: string
      contentHash: string
      markdown: string
    }
  /** 时间线里内联的图片(`data:` 地址,没有文件路径):内容即快照,同名的两张按产生它的 part 区分。 */
  | { kind: "InlineMedia"; workspace: WorkspaceIdentity; sessionID: string; partID: string; name: string; mime: string; url: `data:${string}` }

export type PreviewHistory = { entries: readonly PreviewSource[]; cursor: number }

export const EMPTY_HISTORY: PreviewHistory = { entries: [], cursor: -1 }

/** 来源身份:同一身份视为同一内容(云产物元数据变化、MCP 卡片数据更新不算换了内容)。 */
export function sourceKey(source: PreviewSource): string {
  switch (source.kind) {
    case "WorkspaceFile":
      return `file\u0000${source.workspace.serverKey}\u0000${source.workspace.directory}\u0000${source.relPath}`
    case "RunArtifact":
      return `artifact\u0000${source.workspace.serverKey}\u0000${source.workspace.directory}\u0000${source.runId}\u0000${source.artifactId}`
    case "McpAppDescriptor":
      return `mcp\u0000${source.owner.serverKey}\u0000${source.owner.directory}\u0000${source.owner.sessionID}\u0000${source.owner.toolCallID}\u0000${source.resourceUri}`
    case "RichBlockSnapshot":
      return `rich\u0000${source.workspace.serverKey}\u0000${source.sessionID}\u0000${source.messageID}\u0000${source.blockKey}\u0000${source.contentHash}`
    case "InlineMedia":
      return `media\u0000${source.workspace.serverKey}\u0000${source.workspace.directory}\u0000${source.sessionID}\u0000${source.partID}`
  }
}

export function currentSource(history: PreviewHistory): PreviewSource | undefined {
  return history.entries[history.cursor]
}

export function openSource(history: PreviewHistory, source: PreviewSource): PreviewHistory {
  const current = currentSource(history)
  if (current && sourceKey(current) === sourceKey(source)) {
    // 同一内容:用更新后的描述(例如云产物刚补到的元数据)替换当前项,位置不变。
    const entries = history.entries.slice()
    entries[history.cursor] = source
    return { entries, cursor: history.cursor }
  }
  const entries = [...history.entries.slice(0, history.cursor + 1), source]
  return { entries, cursor: entries.length - 1 }
}

export function canGoBack(history: PreviewHistory) {
  return history.cursor > 0
}

export function canGoForward(history: PreviewHistory) {
  return history.cursor >= 0 && history.cursor < history.entries.length - 1
}

export function goBack(history: PreviewHistory): PreviewHistory {
  return canGoBack(history) ? { entries: history.entries, cursor: history.cursor - 1 } : history
}

export function goForward(history: PreviewHistory): PreviewHistory {
  return canGoForward(history) ? { entries: history.entries, cursor: history.cursor + 1 } : history
}

/** 预览页签标题。 */
export function sourceTitle(source: PreviewSource): string {
  switch (source.kind) {
    case "WorkspaceFile":
      return source.relPath.split("/").pop() || source.relPath
    case "RunArtifact":
      return source.cloudMeta?.name ?? source.artifactId
    case "McpAppDescriptor":
      return source.resourceUri.replace(/^ui:\/\//, "")
    case "RichBlockSnapshot":
      return RICH_TITLE[richKindOf(source.markdown)] ?? "回答内容"
    case "InlineMedia":
      return source.name || source.mime
  }
}

const RICH_TITLE: Record<string, string> = { mermaid: "流程图", chart: "图表", datatable: "数据表", callout: "提示", math: "公式" }

function richKindOf(markdown: string) {
  return (/^\s*(?:`{3,}|~{3,})\s*([a-z]+)/i.exec(markdown)?.[1] ?? "").toLowerCase()
}
