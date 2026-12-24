// #1994 §4.3.3:renderer 读扩展状态投影的唯一入口(定制中心之外的面 —— 会话里的隔离横幅、后台问题提醒)。
// 只读 main 给的 `extensions.status()`;投影变了(`onStatusChanged`)就重读。没有这条通道时如实报错,不编状态。
import { createResource, onCleanup } from "solid-js"
import type { ExtensionStatusProjectionV1 } from "../../../../ext/host/shared/extension-status-projection"
import { extensionsIpc } from "./ext-ipc"

export function useExtensionStatus(directory: () => string | undefined, enabled: () => boolean = () => true) {
  const [view, { refetch }] = createResource(
    () => (enabled() ? (directory() ?? "") : false),
    async (dir): Promise<readonly ExtensionStatusProjectionV1[]> => {
      const api = extensionsIpc()
      if (!api) throw new Error("extensions-unavailable")
      const items = await api.status(dir ? { directory: dir } : undefined)
      return Array.isArray(items) ? items : []
    },
  )
  const api = extensionsIpc()
  if (api)
    onCleanup(
      api.onStatusChanged(() => {
        if (enabled()) void refetch()
      }),
    )
  return {
    projections: (): readonly ExtensionStatusProjectionV1[] => (view.error ? [] : (view() ?? [])),
    error: () => !!view.error,
    refresh: refetch,
  }
}

/** 同一个包在同一作用域的投影。 */
export const projectionFor = (projections: readonly ExtensionStatusProjectionV1[] | undefined, packageId: string, scopeKey: string) =>
  projections?.find((item) => item.packageId === packageId && item.scopeKey === scopeKey)
