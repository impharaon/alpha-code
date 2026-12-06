// alpha-code#1569 AC1(R5)—— 侧栏 4 个 localStorage 键:首读之前从旧名复制到新名并删旧。
import { describe, expect, test } from "bun:test"
import {
  isProjectCollapsed,
  migrateLegacyStorageKeys,
  setProjectCollapsed,
  setSidebarWidth,
  SIDEBAR_DEFAULT_WIDTH,
  SIDEBAR_MIN_WIDTH,
  sidebarMaxWidth,
  sidebarWidth,
} from "./sidebar-state"

function mapStorage(initial: Record<string, string>) {
  const map = new Map(Object.entries(initial))
  return {
    map,
    storage: {
      getItem: (key: string) => map.get(key) ?? null,
      setItem: (key: string, value: string) => void map.set(key, value),
      removeItem: (key: string) => void map.delete(key),
    },
  }
}

describe("migrateLegacyStorageKeys", () => {
  test("4 对键:旧值复制到新名、旧键删除;新键已在则留新删旧;别的键不动", () => {
    const { map, storage } = mapStorage({
      "alpha.sidebar.collapsed": "1",
      "alpha.sidebar.expanded": '["/p"]',
      "alpha.sidebar.hidden": '["/old"]',
      "alpha.sidebar.viewed": '{"ses_1":5}',
      "codepuppy.sidebar.hidden": '["/already-new"]',
      "other.key": "x",
    })
    migrateLegacyStorageKeys(storage)
    expect(Object.fromEntries(map)).toEqual({
      "codepuppy.sidebar.collapsed": "1",
      "codepuppy.sidebar.expanded": '["/p"]',
      "codepuppy.sidebar.hidden": '["/already-new"]',
      "codepuppy.sidebar.viewed": '{"ses_1":5}',
      "other.key": "x",
    })
  })

  test("没有旧键 ⇒ 什么都不写", () => {
    const { map, storage } = mapStorage({ "codepuppy.sidebar.collapsed": "0" })
    migrateLegacyStorageKeys(storage)
    expect(Object.fromEntries(map)).toEqual({ "codepuppy.sidebar.collapsed": "0" })
  })
})

// #1927(DESIGN-v033-shell-layout-a11y §4.8):左栏宽度的权威与「收起集合」。这里没有窗口与 localStorage(bun 进程),
// 只看规则本身;拖动、写存储与按窗口收敛的显示在 test-component/app-shell.cases.ts 里用真外壳量。
describe("#1927 左栏宽度与收起项目", () => {
  test("默认 248;下限 200(存储只夹下限,不设固定上限);取整", () => {
    expect([SIDEBAR_MIN_WIDTH, SIDEBAR_DEFAULT_WIDTH]).toEqual([200, 248])
    expect(sidebarWidth()).toBe(248)
    setSidebarWidth(150)
    expect(sidebarWidth()).toBe(200)
    setSidebarWidth(900.4)
    expect(sidebarWidth()).toBe(900)
    setSidebarWidth(248)
  })

  test("显示上限按窗口收敛:窗口宽 − 窄轨 48 − 会话最小宽 480,不低于下限", () => {
    expect(sidebarMaxWidth(1280)).toBe(752)
    expect(sidebarMaxWidth(1000)).toBe(472)
    expect(sidebarMaxWidth(600)).toBe(200)
  })

  test("收起集合:默认全部展开;逐个收起与展开,互不影响", () => {
    expect(isProjectCollapsed("/work/a")).toBe(false)
    setProjectCollapsed("/work/a", true)
    expect([isProjectCollapsed("/work/a"), isProjectCollapsed("/work/b")]).toEqual([true, false])
    setProjectCollapsed("/work/a", false)
    expect(isProjectCollapsed("/work/a")).toBe(false)
  })
})
