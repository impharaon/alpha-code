// 外壳的路由处置(#1911 3A):URL 的解析只用 `shared/route-manifest` 的唯一解析器,这里只决定解析结果在外壳里怎么落地。
//   首页 / 新对话 / 规范会话 → 交给对话主区渲染;
//   `/:dir` → 按清单的组合关系转到同目录的新对话入口;
//   旧 `/:dir/session/:id`(不带服务器段)→ 只有一个服务器时转到它的规范会话地址,推不出唯一服务器就回首页(不猜)。
import { hrefFor, parseRoute, type Route } from "../../shared/route-manifest"

export type ShellRouteOutcome = { kind: "render"; route: Route } | { kind: "redirect"; href: string }

export function resolveShellRoute(pathname: string, search: string, serverKeys: readonly string[]): ShellRouteOutcome {
  const route = parseRoute(pathname, search)
  if (route.identity.routeId === "directory" && route.kind === "directory") return { kind: "redirect", href: hrefFor.sessionAdmission(route.directory) }
  if (route.identity.routeId === "legacy-session" && route.kind === "session" && route.id) {
    const [only, ...rest] = serverKeys
    return { kind: "redirect", href: only && rest.length === 0 ? hrefFor.session(only, route.id) : hrefFor.home() }
  }
  return { kind: "render", route }
}
