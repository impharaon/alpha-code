// #2000:问题入口、对话里的提醒与对话里的安装卡上的那一个动作 —— 同一个包、同一份投影、同一条路。
// 授权与填写密钥都打开定制中心里那一个对话框(管理页的 prompt_oauth / prompt_api_key),不另起一套。
import type { ExtensionStatusProjectionV1 } from "../../../../ext/host/shared/extension-status-projection"
import { extIpc, extensionsIpc } from "./ext-ipc"
import { installedRowKey, openExtHubAt, openPackageManagement, type HubSection, type PackageScopeRef } from "./ext-hub-state"
import type { ExtensionProblemAction } from "./extension-status-word"

/** 原生单条连接器(没有包管理页)的服务名。 */
const nativeConnectorOf = (item: ExtensionStatusProjectionV1) =>
  item.surface === "native" ? item.components.find((component) => component.kind === "mcp" && component.name)?.name : undefined

const viewConnector = (name: string) => openExtHubAt("connectors", installedRowKey("mcp", name))

/**
 * 跑这个包的问题动作。`authenticate` 给了就让原生连接器当场走窗口的同一份登录;没给就带到它在定制中心的那一行。
 * 重连 / 重试失败(例如要重新允许)时带到管理页,由用户确认,不在后台替他放行。
 */
export async function runExtensionProblemAction(
  item: ExtensionStatusProjectionV1,
  kind: ExtensionProblemAction,
  options: { section?: HubSection; scope?: PackageScopeRef; authenticate?: (connector: string) => Promise<unknown> } = {},
): Promise<void> {
  const connector = nativeConnectorOf(item)
  if (connector && kind === "authorize" && options.authenticate) {
    await options.authenticate(connector).catch(() => undefined)
    return
  }
  if (connector && (kind === "authorize" || kind === "configure" || kind === "view")) return viewConnector(connector)
  if (item.surface === "native" && kind === "view") return openExtHubAt("connectors")
  const section = options.section ?? "connectors"
  // `scope`:同一个包装在全局与项目里时,打开的是这一份(缺席 = 按 id 找第一份)。
  const scope = options.scope
  if (kind === "authorize") return openPackageManagement(item.packageId, section, scope, "prompt_oauth")
  if (kind === "configure") return openPackageManagement(item.packageId, section, scope, "prompt_api_key")
  if (kind === "view") return openPackageManagement(item.packageId, section, scope)
  const key = { packageId: item.packageId, scopeKey: item.scopeKey }
  const recovered = await (kind === "retry" && item.components.some((component) => component.loaded === "tripped")
    ? extIpc.hostCode.recover({ ...key, action: "retry" }).then((result) => result.ok)
    : (extensionsIpc()?.reconnect(key).then((result) => result.ok) ?? Promise.resolve(false))
  ).catch(() => false)
  if (recovered) return
  if (connector) viewConnector(connector)
  else if (item.surface === "native") openExtHubAt("connectors")
  else openPackageManagement(item.packageId, section, scope)
}
