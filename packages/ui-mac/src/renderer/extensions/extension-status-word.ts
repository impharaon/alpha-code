// #2000:一个包在一个文件夹里只有一个状态,由 main 的投影给出(`shared/extension-status-projection.ts`);
// 这里是它在界面上的唯一一张词表 —— 定制中心列表与左栏、详情页头、问题入口、对话里的安装卡都只读这里。
// 冻结稿 `2026-12-07-1994-ux-convergence/frames.html#hub-stage-status` 的状态矩阵:左栏一个词(已启用只有绿点),
// 问题入口一句话 + 一个动作。只有这个包自己的操作在跑时才转圈。
import type { Status } from "../design-system/contracts"
import type { ExtensionStatusProjectionV1 } from "../../../../ext/host/shared/extension-status-projection"

export type ExtensionProblemAction = "authorize" | "configure" | "reconnect" | "retry" | "view"

export type ExtensionStatusWord = {
  /** 矩阵里的那一行;界面据此挂测试锚点。 */
  key: ExtensionStatusWord["state"]
  state:
    | "installing"
    | "applying"
    | "reconnecting"
    | "removing"
    | "connecting"
    | "checking_connection"
    | "disabled"
    | "needs_config"
    | "needs_auth"
    | "authorized_disconnected"
    | "startup_isolated"
    | "auth_failed"
    | "failed"
    | "not_git_repo"
    | "enabled"
  tone: Status
  text: string
  /** 只有这个包自己的操作在跑:转圈。 */
  busy: boolean
  /** 问题入口里的那一条;没有 = 不是问题(已启用、正在连、已关闭、在这个文件夹里不适用)。 */
  problem?: { title: (name: string) => string; attention: boolean; action: { label: string; kind: ExtensionProblemAction } }
  /** 名称旁要不要写出来:已启用只有绿点,不写字。 */
  quiet: boolean
}

export const ACTION_LABEL: Record<ExtensionProblemAction, string> = {
  authorize: "登录",
  configure: "填写密钥",
  reconnect: "重连",
  retry: "重试",
  view: "查看",
}

const word = (
  state: ExtensionStatusWord["state"],
  tone: Status,
  text: string,
  extra: { busy?: boolean; quiet?: boolean; problem?: { title: (name: string) => string; attention: boolean; action: ExtensionProblemAction } } = {},
): ExtensionStatusWord => ({
  key: state,
  state,
  tone,
  text,
  busy: extra.busy ?? false,
  quiet: extra.quiet ?? false,
  ...(extra.problem ? { problem: { title: extra.problem.title, attention: extra.problem.attention, action: { label: ACTION_LABEL[extra.problem.action], kind: extra.problem.action } } } : {}),
})

/** 投影 → 唯一的状态词。投影还没给出结论(`unknown`)时不写状态,不猜。 */
export function extensionStatusWord(item: ExtensionStatusProjectionV1): ExtensionStatusWord | undefined {
  switch (item.operation.kind) {
    case "installing":
      return word("installing", "running", "正在安装", { busy: true })
    case "reconnecting":
      return word("reconnecting", "running", "正在连接工具", { busy: true })
    case "removing":
      return word("removing", "running", "正在卸载", { busy: true })
    case "activating":
    case "updating":
      return word("applying", "running", "正在生效", { busy: true })
  }
  // AC-12:main 这一轮读不到引擎、这个包也还没有一次有效观测(冷启动)—— 尚未核实,说「检查中」,与详情页同一规则(connectorChecking)。
  if (item.observation === "unavailable" && item.readiness.loaded === "unknown") return word("checking_connection", "running", "检查中")
  switch (item.display.state) {
    case "disabled":
      return word("disabled", "idle", "已关闭")
    case "needs_config":
      return word("needs_config", "warning", "待配置", { problem: { title: (name) => `${name} 缺少密钥`, attention: true, action: "configure" } })
    case "needs_auth":
      return word("needs_auth", "warning", "需要登录", { problem: { title: (name) => `${name} 需要登录`, attention: true, action: "authorize" } })
    case "authorized_disconnected":
      return word("authorized_disconnected", "warning", "工具未连接", { problem: { title: (name) => `${name} 工具未连接`, attention: false, action: "reconnect" } })
    case "connecting":
      // 引擎自己在连(别的包重载也会让它短暂 pending)不是这个包的操作:写字,不转圈。
      return word("connecting", "running", "正在连接工具")
    case "startup_isolated":
      return word("startup_isolated", "error", "启动异常", { problem: { title: (name) => `${name} 启动异常，已暂停`, attention: false, action: "retry" } })
    case "error":
      return item.components.some((component) => component.auth.kind === "client_config_error")
        ? word("auth_failed", "error", "登录失败", { problem: { title: (name) => `${name} 登录失败`, attention: true, action: "authorize" } })
        : word("failed", "error", "未能启用", { problem: { title: (name) => `${name} 未能启用`, attention: false, action: "view" } })
    case "inapplicable":
      // 这个连接器只是在这个文件夹里用不上:说明原因,不算问题,没有重连。
      return word("not_git_repo", "idle", "这个文件夹不是 Git 仓库")
    case "enabled":
      return word("enabled", "success", "已启用", { quiet: true })
    default:
      return undefined
  }
}

/**
 * 投影还在动:本包自己的操作在跑,或引擎这一轮确实观测到它在连。main 读不到引擎时给的「正在连接」(observation 为 unavailable)
 * 不是观测 —— 不据它一直转圈、一直轮询,也不压住上一次动作的结果。
 */
export function extensionSettling(item: ExtensionStatusProjectionV1 | undefined): boolean {
  return !!item && (item.operation.kind !== "idle" || (item.display.state === "connecting" && item.observation === "current"))
}

/** 定制中心行上的那个小字的色调(沿用行内状态小字的四档)。 */
export function rowToneOf(item: ExtensionStatusWord): "warn" | "err" | "off" | "progress" {
  if (item.busy) return "progress"
  if (item.tone === "warning") return "warn"
  if (item.tone === "error") return "err"
  return "off"
}
