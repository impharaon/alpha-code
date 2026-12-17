// 回合完成、出错与待批准的系统通知(#1911 3A;spec 能力保留表「通知(助手/审批/错误)」)。
// 是否通知由用户的三个通知开关决定,是否响提示音由三个提示音开关决定;窗口在前台时宿主不弹(宿主 notify 自己判断)。
// 点击通知回到那个对话。
import type { CodePuppySettings } from "../../shared/settings-adapters"
import type { EngineEvent } from "../../shared/engine-types"
import { t } from "../i18n"
import { actionVerbKey } from "../codepuppy-ui/permission-verbs"

export type ShellNotification = { kind: "agent" | "permissions" | "errors"; sessionID: string; title: string; body?: string }

export function notificationFor(event: EngineEvent, settings: CodePuppySettings["notifications"] | undefined): ShellNotification | undefined {
  if (!settings) return undefined
  switch (event.type) {
    case "session.idle":
      return settings.agent ? { kind: "agent", sessionID: event.properties.sessionID, title: "助手已完成回答" } : undefined
    case "session.error":
      return settings.errors ? { kind: "errors", sessionID: event.properties.sessionID, title: "对话出错了", body: event.properties.error.data.message } : undefined
    case "permission.asked":
      // 正文说要做什么(与审批卡同一套人话动词),不露引擎里的动作名(UX-12)。
      return settings.permissions
        ? { kind: "permissions", sessionID: event.properties.sessionID, title: "有操作等待你批准", body: t(actionVerbKey(event.properties.permission)) }
        : undefined
    default:
      return undefined
  }
}

/** 这个事件该响哪一段提示音(设置里的 id);开关关着或不是这三类事件返回 undefined。与系统通知各自独立判断。 */
export function soundFor(event: EngineEvent, sounds: CodePuppySettings["sounds"] | undefined): string | undefined {
  if (!sounds) return undefined
  switch (event.type) {
    case "session.idle":
      return sounds.agentEnabled ? sounds.agent : undefined
    case "session.error":
      return sounds.errorsEnabled ? sounds.errors : undefined
    case "permission.asked":
      return sounds.permissionsEnabled ? sounds.permissions : undefined
    default:
      return undefined
  }
}

/**
 * 子会话(子代理)的完成与出错不提醒,只提醒用户自己发起的那条对话(与原通知同口径)。
 * 自动化运行的回合由自动化自己的结局通知负责:完成只提醒归属确定是用户输入的回合,出错不提醒自动化回合(DESIGN-desktop-execution-feedback §4.1)。
 */
export function remindsFor(event: EngineEvent, parentOf: (sessionID: string) => string | undefined): boolean {
  if (event.type !== "session.idle" && event.type !== "session.error") return true
  if (event.type === "session.idle" ? event.properties.owner !== "user" : event.properties.owner === "automation") return false
  const sessionID = (event.properties as { sessionID?: string }).sessionID
  return !sessionID || !parentOf(sessionID)
}
