// design §4.6 SessionInspectorService:上下文来源与水位、会话统计与导出(导出只在用户点击时由 main 弹保存框)。
import type { ContextBreakdownResult, ContextMeterResult, SessionExportFormat, SessionExportResult, SessionRef, SessionStatsResult } from "../../shared/domain-services"

export type { ContextBreakdownResult, ContextMeterResult, ContextSource, SessionRef, SessionStatsResult } from "../../shared/domain-services"

export type SessionInspectorService = {
  /** 输入框圆环的水位:切会话就读,只读最新一页(#2000 F6)。 */
  contextBreakdown(ref: SessionRef): Promise<ContextMeterResult>
  /** 上下文弹层的来源与分项:只在打开弹层时读。 */
  contextDetail(ref: SessionRef): Promise<ContextBreakdownResult>
  stats(ref: SessionRef): Promise<SessionStatsResult>
  exportSession(ref: SessionRef & { format: SessionExportFormat }): Promise<SessionExportResult>
}

/** 一份文件存进了某个工作区(`#1938`):文件页签据此重读受影响的目录。 */
export type WorkspaceFileSaved = { directory: string; relPath: string }
const WORKSPACE_FILE_SAVED = "codepuppy:workspace-file-saved"

/** 订阅「存进工作区」的回执;返回退订。 */
export function onWorkspaceFileSaved(listener: (saved: WorkspaceFileSaved) => void): () => void {
  const handler = (event: Event) => listener((event as CustomEvent<WorkspaceFileSaved>).detail)
  window.addEventListener(WORKSPACE_FILE_SAVED, handler)
  return () => window.removeEventListener(WORKSPACE_FILE_SAVED, handler)
}

export const sessionInspectorService: SessionInspectorService = {
  contextBreakdown: (ref) => window.api.sessionInspector.contextBreakdown(ref),
  contextDetail: (ref) => window.api.sessionInspector.contextDetail(ref),
  stats: (ref) => window.api.sessionInspector.stats(ref),
  // 只在 main 判定存进了会话工作区时广播(renderer 不自己比路径)。
  exportSession: async (ref) => {
    const result = await window.api.sessionInspector.exportSession(ref)
    if (result.ok && result.savedInWorkspace) {
      const detail: WorkspaceFileSaved = { directory: ref.directory, relPath: result.savedInWorkspace.relPath }
      window.dispatchEvent(new CustomEvent(WORKSPACE_FILE_SAVED, { detail }))
    }
    return result
  },
}
