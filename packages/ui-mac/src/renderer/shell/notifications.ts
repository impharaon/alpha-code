// 回合完成、出错与待批准的系统通知(#1911 3A;spec 能力保留表「通知(助手/审批/错误)」)。
// 是否通知由用户的三个通知开关决定;窗口在前台时宿主不弹(宿主 notify 自己判断)。点击通知回到那个对话。
import type { CodePuppySettings } from "../../shared/settings-adapters"
import type { EngineEvent } from "../../shared/engine-types"

export type ShellNotification = { kind: "agent" | "permissions" | "errors"; sessionID: string; title: string; body?: string }

export function notificationFor(event: EngineEvent, settings: CodePuppySettings["notifications"] | undefined): ShellNotification | undefined {
  if (!settings) return undefined
  switch (event.type) {
    case "session.idle":
      return settings.agent ? { kind: "agent", sessionID: event.properties.sessionID, title: "助手已完成回答" } : undefined
    case "session.error":
      return settings.errors ? { kind: "errors", sessionID: event.properties.sessionID, title: "对话出错了", body: event.properties.error.data.message } : undefined
    case "permission.asked":
      return settings.permissions ? { kind: "permissions", sessionID: event.properties.sessionID, title: "有操作等待你批准", body: event.properties.permission } : undefined
    default:
      return undefined
  }
}
