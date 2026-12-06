// I-11 / BR-07(方案 C):sidecar 换代引起的整页重载后,路由从重载前的位置起步。位置的读写与起点规则在 reload-place-store.ts。
// DESIGN-v033-plugins-preview-office §4.9(`#1951`):起点按挂载时的活动服务器决定(换服务器的交接优先,重载前的位置只给第一次挂载)。
import { createComponent, mergeProps } from "solid-js"
import { MemoryRouter, createMemoryHistory, type MemoryRouterProps } from "@solidjs/router"
import { useServer } from "./stores/engine-server"
import { routeStart } from "./reload-place-store"

export { handOffRoute, placeAfterReload, rememberHub, rememberRoute, restoredRoute, routeStart, type ReloadPlace } from "./reload-place-store"

/** MemoryRouter 的 history:起点按 routeStart(挂载时的服务器),否则与 createMemoryHistory() 相同(从「/」起步)。 */
export function restoredHistory(serverKey?: string) {
  const history = createMemoryHistory()
  const route = routeStart(serverKey)
  if (route) history.set({ value: route, replace: true })
  return history
}

/** renderer/index.tsx 交给 ShellRoutes 的路由:MemoryRouter,起点按 restoredHistory(挂载时的活动服务器)。 */
export function RestoredMemoryRouter(props: MemoryRouterProps) {
  const server = useServer()
  return createComponent(MemoryRouter, mergeProps(props, { history: restoredHistory(server.key) }))
}
