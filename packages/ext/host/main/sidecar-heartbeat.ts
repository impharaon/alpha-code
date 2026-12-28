import { runtimePluginRefusals } from "@opencode/plugin/codepuppy-runtime-plugins"
import { runtimeSnapshotCache } from "../shared/extension-runtime-snapshot-read"
import { HOST_CODE_TIMING } from "../shared/host-code"
import type { SidecarMessage } from "./sidecar-protocol"

/**
 * 从现在起定时说:本进程还活着、哪些插件没肯跑、照哪一版包列表做事。返回的函数收下启动时读到的那一版,之后送达一版跟一版。
 * 不是心跳时再读一次文件:那会比照它做事的各处更早。
 */
export function startHeartbeat(post: (message: SidecarMessage) => void, root: string) {
  let revision: number | undefined
  const heartbeat = setInterval(() => {
    try { post({ type: "engine.heartbeat", refusals: runtimePluginRefusals(), revision }) } catch { clearInterval(heartbeat) }
  }, HOST_CODE_TIMING.heartbeat)
  heartbeat.unref()
  return (read: number) => {
    revision = read
    runtimeSnapshotCache().subscribe(root, (index) => { revision = index?.revision })
  }
}
