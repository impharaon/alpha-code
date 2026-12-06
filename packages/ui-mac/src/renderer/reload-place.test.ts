// DESIGN-v033-plugins-preview-office §4.9(`#1951`,§10 R28):换活动服务器会卸载并重挂整个路由,重挂后的路由起点由 restoredHistory 决定。
// 要换服务器的导航先 handOffRoute(目标键, href),再改活动服务器 —— 重挂后从 href 起步。规则(依次):
//   1. 有交接且交接的键 = 挂载时的服务器 ⇒ 用 href;
//   2. 有交接但键不等 ⇒ 丢弃交接(不回跳那台服务器),落到下一条;
//   3. 本页第一次挂载路由 ⇒ 用重载前的位置;之后的挂载不再用它;
//   4. 否则从「/」起步。交接与重载位置都是用一次即清。
// 起点的判定在 reload-place-store.ts(不引路由库;单测进程里 @solidjs/router 的服务端构建一加载就抛);
// reload-place.ts 的 RestoredMemoryRouter 用它建 MemoryRouter 的 history,挂载那一跳由
// test-component/automation-run-route.cases.ts 在真路由里守着。
import { afterEach, beforeEach, describe, expect, test } from "bun:test"
import { handOffRoute, resetRouteHandOffForTests, routeStart } from "./reload-place-store"

const PLACE = "codepuppy.place.v1"
const values = new Map<string, string>()
const storage = {
  getItem: (key: string) => values.get(key) ?? null,
  setItem: (key: string, value: string) => void values.set(key, value),
  removeItem: (key: string) => void values.delete(key),
}
const original = { sessionStorage: (globalThis as { sessionStorage?: unknown }).sessionStorage, entries: performance.getEntriesByType }
let navigationType = "navigate"

beforeEach(() => {
  values.clear()
  navigationType = "navigate"
  ;(globalThis as { sessionStorage?: unknown }).sessionStorage = storage
  performance.getEntriesByType = ((type: string) => (type === "navigation" ? [{ type: navigationType }] : [])) as typeof performance.getEntriesByType
  resetRouteHandOffForTests()
})

afterEach(() => {
  ;(globalThis as { sessionStorage?: unknown }).sessionStorage = original.sessionStorage
  performance.getEntriesByType = original.entries
})

const start = (serverKey: string) => routeStart(serverKey) ?? "/"

describe("#1951 路由交接绑定目标服务器", () => {
  test("交接的键 = 挂载时的服务器 ⇒ 从交接的地址起步;只用一次", () => {
    handOffRoute("http://127.0.0.1:65534", "/server/auto/session/ses_run")
    expect(start("http://127.0.0.1:65534")).toBe("/server/auto/session/ses_run")
    expect(start("http://127.0.0.1:65534")).toBe("/")
  })

  test("键不等 ⇒ 丢弃交接:这一次从「/」起步,之后那台服务器挂上也不回跳", () => {
    handOffRoute("http://127.0.0.1:65534", "/server/auto/session/ses_run")
    expect(start("sidecar")).toBe("/")
    expect(start("http://127.0.0.1:65534")).toBe("/")
  })

  test("后一次交接取代前一次", () => {
    handOffRoute("sidecar", "/first")
    handOffRoute("sidecar", "/second")
    expect(start("sidecar")).toBe("/second")
  })
})

describe("#1951 重载前的位置只给本页第一次挂载", () => {
  test("重载来的页面:第一次挂载用重载前的位置,换服务器后的重挂不再回到它", () => {
    navigationType = "reload"
    values.set(PLACE, JSON.stringify({ route: "/server/sidecar/session/ses_before" }))
    expect(start("sidecar")).toBe("/server/sidecar/session/ses_before")
    expect(start("wsl:Ubuntu")).toBe("/")
    expect(start("sidecar")).toBe("/")
  })

  test("第一次挂载就有匹配的交接 ⇒ 交接优先,重载前的位置也随之作废", () => {
    navigationType = "reload"
    values.set(PLACE, JSON.stringify({ route: "/server/sidecar/session/ses_before" }))
    handOffRoute("sidecar", "/server/sidecar/session/ses_now")
    expect(start("sidecar")).toBe("/server/sidecar/session/ses_now")
    expect(start("sidecar")).toBe("/")
  })

  test("不是重载来的页面 ⇒ 第一次挂载从「/」起步(冷启动交给启动落地)", () => {
    values.set(PLACE, JSON.stringify({ route: "/server/sidecar/session/ses_before" }))
    expect(start("sidecar")).toBe("/")
  })
})
