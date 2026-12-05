// 插件包会话生命周期的窗口一侧(DESIGN-local-plugin-install v3.1 S-03;权威登记 `plugin-hook-lifecycle`)。
//
// 本机内嵌引擎上正在看的会话要告诉 main(`pluginSessionViewed`),main 退出 / 换代时据此结算。离开这个会话 —— 路由去别处、
// 删掉它 —— 先经 main 的私有 SessionEnd(`pluginSessionLeave`)等回执,回执到了才放行路由;回执前用户没有换去别处才重试那次导航。
// 去同一个会话不算离开;远端服务器(WSL / 自动化引擎)上的会话不归本机插件管。
// 路由挂载点(PluginSessionLifecycle)在 root.tsx 的路由出口里;本文件不引路由库,判定可以单独测。
import { parseRoute } from "../../shared/route-manifest"

/** 本机内嵌引擎的服务器身份(index.tsx 的 LOCAL_SERVER_KEY;插件只在它上面运行)。 */
export const PLUGIN_SESSION_SERVER = "sidecar"

export type PluginSessionLeave = { sessionId: string; action: "leave"; reason: "clear" | "resume" }
export type PluginSessionBridge = {
  viewed(sessionId: string | undefined): Promise<void>
  leave(input: PluginSessionLeave): Promise<void>
}

export const windowPluginSessionBridge = (): PluginSessionBridge => ({
  viewed: (sessionId) => window.api.pluginSessionViewed(sessionId),
  leave: (input) => window.api.pluginSessionLeave(input),
})

/** 这条地址是不是本机插件会话;是就给会话 id。 */
export function pluginSessionOf(path: string): string | undefined {
  const route = parseRoute(path)
  return route.kind === "session" && route.serverKey === PLUGIN_SESSION_SERVER && route.id ? route.id : undefined
}

/** 路由离开事件里本守卫用到的那几项(@solidjs/router 的 BeforeLeaveEventArgs)。 */
export type LeaveEvent = { to: string | number; defaultPrevented: boolean; preventDefault(): void; retry(force?: boolean): void }

/** 离开守卫:从本机插件会话离开时先拦下导航,等 SessionEnd 回执,用户这期间没去别处才重放那次导航。 */
export function createPluginLeaveGuard(input: { current: () => string; leave: PluginSessionBridge["leave"] }) {
  let retrying = false
  return (event: LeaveEvent) => {
    if (retrying) {
      retrying = false
      return
    }
    if (event.defaultPrevented) return
    const from = input.current()
    const sessionId = pluginSessionOf(from)
    if (!sessionId) return
    const destination = typeof event.to === "string" ? parseRoute(event.to) : undefined
    if (destination?.kind === "session" && destination.serverKey === PLUGIN_SESSION_SERVER && destination.id === sessionId) return
    event.preventDefault()
    const reason = typeof event.to === "number" || destination?.kind === "session" ? "resume" : "clear"
    void input
      .leave({ sessionId, action: "leave", reason })
      .catch((error: unknown) => console.warn("runtime-failed: package session leave", error))
      .finally(() => {
        if (input.current() !== from) return
        retrying = true
        event.retry()
      })
  }
}

/** 删会话之前:本机插件会话先结束(等回执;结束失败就不删)。 */
export async function leaveBeforeDelete(serverKey: string | undefined, sessionId: string, bridge: PluginSessionBridge = windowPluginSessionBridge()) {
  if (serverKey === PLUGIN_SESSION_SERVER) await bridge.leave({ sessionId, action: "leave", reason: "clear" })
}
