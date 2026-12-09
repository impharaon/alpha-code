// 组件用例的 ServerInfo(DESIGN-v033-core-reliability §4.3):生产里 hook 只拿窗口给的唯一客户端与共享事件流,不再自建;
// 用例没有窗口,就在这里按引擎地址建一份客户端,事件按订阅方各订一条(与原来 hook 自己的后备流同一份投影)。
import { createEngineClient, type EngineClientOptions } from "../src/renderer/services/engine-client"
import { streamEngineEvents } from "../src/renderer/services/engine-events"
import type { ServerInfo } from "../src/renderer/sidebar/use-projects"

export function serverInfoFor(input: Omit<ServerInfo, "client" | "events">, options: { internalDirectories?: EngineClientOptions["internalDirectories"] } = {}): ServerInfo {
  const client = createEngineClient({ type: "sidecar", variant: "base", http: { url: input.baseUrl } }, { ...(input.fetch ? { fetch: input.fetch } : {}), ...options })
  return {
    ...input,
    client,
    events(listener) {
      const abort = new AbortController()
      void streamEngineEvents(client.api, listener, { signal: abort.signal, internalDirectories: client.internalDirectories }).catch(() => {})
      return () => abort.abort()
    },
  }
}
