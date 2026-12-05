// design §4.6 SessionInspectorService:上下文来源与水位、会话统计与导出(导出只在用户点击时由 main 弹保存框)。
import type { ContextBreakdownResult, SessionExportFormat, SessionExportResult, SessionRef, SessionStatsResult } from "../../shared/domain-services"

export type { ContextBreakdownResult, ContextSource, SessionRef, SessionStatsResult } from "../../shared/domain-services"

export type SessionInspectorService = {
  contextBreakdown(ref: SessionRef): Promise<ContextBreakdownResult>
  stats(ref: SessionRef): Promise<SessionStatsResult>
  exportSession(ref: SessionRef & { format: SessionExportFormat }): Promise<SessionExportResult>
}

export const sessionInspectorService: SessionInspectorService = {
  contextBreakdown: (ref) => window.api.sessionInspector.contextBreakdown(ref),
  stats: (ref) => window.api.sessionInspector.stats(ref),
  exportSession: (ref) => window.api.sessionInspector.exportSession(ref),
}
