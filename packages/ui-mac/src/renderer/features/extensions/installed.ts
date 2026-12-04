// 已安装扩展的只读清单(安装账本 global + 当前项目),定制中心左栏与 ⌘K 的「扩展」结果共用(#1911 3A)。
import type { InstallLedgerView, InstallReceipt, InstallReceiptType } from "../../../preload/types"
import type { HubSection } from "../../extensions/ext-hub-state"

export type InstalledExtension = { key: string; name: string; type: InstallReceiptType; scope: InstallReceipt["scope"]; section: HubSection }

/** 账本类型 → 定制中心的页签:连接器收 MCP / 套件 / 插件 / 云;技能收技能与命令;助手收助手。 */
export function sectionOfType(type: InstallReceiptType): HubSection {
  if (type === "skill" || type === "command") return "skills"
  if (type === "agent") return "agents"
  return "connectors"
}

/** 账本视图 → 去重后的已安装列表(同名同类的项目级盖过全局级),按名称排序。 */
export function installedFromLedger(view: InstallLedgerView): InstalledExtension[] {
  const byKey = new Map<string, InstalledExtension>()
  for (const receipt of [...view.global, ...view.project]) {
    const key = `${receipt.type}:${receipt.name}`
    byKey.set(key, { key, name: receipt.name, type: receipt.type, scope: receipt.scope, section: sectionOfType(receipt.type) })
  }
  return [...byKey.values()].sort((a, b) => a.name.localeCompare(b.name))
}
