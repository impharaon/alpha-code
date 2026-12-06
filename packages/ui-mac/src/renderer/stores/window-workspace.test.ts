// DESIGN-v033-core-reliability §4.2(#1920):首页的显式选择与会话最后一次已解析的目录住在窗口级,跨整页重载存活。
// 用例经工厂注入「上一页存下的东西」与写口,不碰真实存储;读回走同一份解析。
import { describe, expect, test } from "bun:test"
import { createWindowWorkspace, type WindowWorkspacePlace } from "./window-workspace"

function persisted() {
  let saved: WindowWorkspacePlace | undefined
  return { persist: (place: WindowWorkspacePlace) => void (saved = structuredClone(place)), saved: () => saved }
}

describe("window workspace (#1920)", () => {
  test("the home choice and each session's last directory are kept and come back after a reload", () => {
    const store = persisted()
    const first = createWindowWorkspace({ persist: store.persist })
    expect(first.homeChoice()).toBeUndefined()
    first.chooseHome({ serverKey: "sidecar", directory: "/work/a" })
    first.rememberSessionDirectory("ses_1", "/work/a")
    first.rememberSessionDirectory("ses_2", "/work/b")
    const reloaded = createWindowWorkspace({ seed: store.saved(), persist: () => {} })
    expect(reloaded.homeChoice()).toEqual({ serverKey: "sidecar", directory: "/work/a" })
    expect(reloaded.lastSessionDirectory("ses_1")).toBe("/work/a")
    expect(reloaded.lastSessionDirectory("ses_2")).toBe("/work/b")
    expect(reloaded.lastSessionDirectory("ses_3")).toBeUndefined()
  })

  test("an explicit clear forgets the home choice; a session moving to another directory replaces its entry", () => {
    const store = persisted()
    const workspace = createWindowWorkspace({ persist: store.persist })
    workspace.chooseHome({ serverKey: "sidecar", directory: "/work/a" })
    workspace.rememberSessionDirectory("ses_1", "/work/a")
    workspace.rememberSessionDirectory("ses_1", "/work/c")
    workspace.chooseHome(undefined)
    expect(workspace.homeChoice()).toBeUndefined()
    expect(store.saved()).toEqual({ sessions: { ses_1: "/work/c" } })
  })

  test("a malformed saved place is ignored piece by piece", () => {
    const workspace = createWindowWorkspace({
      seed: { home: { serverKey: 1, directory: "/x" }, sessions: { ses_1: "/ok", ses_2: 3, "": "/empty" } },
      persist: () => {},
    })
    expect(workspace.homeChoice()).toBeUndefined()
    expect(workspace.lastSessionDirectory("ses_1")).toBe("/ok")
    expect(workspace.lastSessionDirectory("ses_2")).toBeUndefined()
    for (const seed of [null, "x", [], { sessions: [] }]) expect(createWindowWorkspace({ seed, persist: () => {} }).homeChoice()).toBeUndefined()
  })
})
