// I-11 / BR-07(方案 C):连接器改动让 sidecar 换代时,main 整页重载渲染进程(main/index.ts 的 respawn)。重载后用户仍在原处:
// 同一路由、定制中心照旧开着并停在原来的页签。位置存在本窗口的 sessionStorage,只在当前页面确实由重载而来时才用
// (PerformanceNavigationTiming.type === "reload",webContents.reload() 就是这一种);新开的窗口与冷启动照旧:定制中心关着,
// 侧栏落到新对话。本模块只读写存储(定制中心状态与侧栏共用,不引路由);路由起点见 reload-place.ts。
const KEY = "codepuppy.place.v1"

export type ReloadPlace = { route?: string; hub?: { section: string } }

function read(): ReloadPlace {
  try {
    const value = JSON.parse(sessionStorage.getItem(KEY) ?? "{}") as unknown
    if (!value || typeof value !== "object") return {}
    const place = value as { route?: unknown; hub?: unknown }
    const section = place.hub && typeof place.hub === "object" ? (place.hub as { section?: unknown }).section : undefined
    return {
      ...(typeof place.route === "string" && place.route.startsWith("/") ? { route: place.route } : {}),
      ...(typeof section === "string" ? { hub: { section } } : {}),
    }
  } catch {
    return {}
  }
}

function write(place: ReloadPlace): void {
  try {
    sessionStorage.setItem(KEY, JSON.stringify(place))
  } catch {
    // 存不下只是重载后回不到原处,不影响当前页面。
  }
}

/** 当前页面由重载本窗口而来(窗口级工作区选择 stores/window-workspace.ts 用同一个判据)。 */
export function pageWasReloaded(): boolean {
  const navigation = performance.getEntriesByType?.("navigation")[0] as { type?: string } | undefined
  return navigation?.type === "reload"
}

/** 本窗口重载之前所在的位置;不是重载来的页面(或什么都没存下)⇒ 空。 */
export function placeAfterReload(): ReloadPlace {
  return pageWasReloaded() ? read() : {}
}

/** 路由每变一次记一次(侧栏的路由 effect)。 */
export function rememberRoute(route: string): void {
  write({ ...read(), route })
}

/** 定制中心开着 ⇒ 记下页签;关上 ⇒ 清掉。 */
export function rememberHub(hub: { section: string } | undefined): void {
  const { hub: _previous, ...rest } = read()
  write(hub ? { ...rest, hub } : rest)
}

/** 重载后路由起点:存下的路由(裸「/」不算,那是冷启动落地之前的过渡位置,照旧交给启动落地)。 */
export function restoredRoute(): string | undefined {
  const route = placeAfterReload().route
  return route && route !== "/" ? route : undefined
}

// DESIGN-v033-plugins-preview-office §4.9 / §10 R28(`#1951`):换活动服务器会卸载并重挂整个路由(EngineServerProvider 按同步 store
// 键控)。要换服务器的导航先 handOffRoute(目标键, href),再改活动服务器;重挂的路由按 routeStart 决定起点(reload-place.ts 建 history)。

/** 一次性的路由交接,绑定目标服务器(不是重载恢复)。 */
let handOff: { serverKey: string; href: string } | undefined
/** 本页是否已经挂过路由:重载前的位置只给第一次挂载用。 */
let mounted = false

/** 要换服务器的导航:记下目标服务器与地址,随后由调用方改活动服务器;重挂的路由若挂在这台服务器上就从 href 起步。 */
export function handOffRoute(serverKey: string, href: string): void {
  handOff = { serverKey, href }
}

/** 只给测试用:回到本页从未挂过路由、没有交接的状态。 */
export function resetRouteHandOffForTests(): void {
  handOff = undefined
  mounted = false
}

/**
 * 一次路由挂载的起点(每次挂载调一次),依次:
 *   1. 有交接且交接的键 = 挂载时的服务器 ⇒ 交接的地址;
 *   2. 有交接但键不等 ⇒ 丢弃交接(不回跳那台服务器),落到下一条;
 *   3. 本页第一次挂载路由 ⇒ 重载前的位置(restoredRoute);之后的挂载不再用它;
 *   4. 否则 undefined(从「/」起步)。交接与重载位置都是用一次即清。
 */
export function routeStart(serverKey: string | undefined): string | undefined {
  const pending = handOff
  handOff = undefined
  const first = !mounted
  mounted = true
  if (pending && pending.serverKey === serverKey) return pending.href
  return first ? restoredRoute() : undefined
}
