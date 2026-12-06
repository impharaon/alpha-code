// DESIGN-v033-core-reliability §4.2(#1920,ADR-056 决定 4 的 window 级):本窗口里用户显式选的首页工作区,与每个会话最后一次已解析出的目录。
// 持久范围同 reload-place-store:跨整页重载存活(sessionStorage,只在页面确实由重载而来时读回),跨应用重启不存活。
// 连接门、重连、整页重载都不清除;只有用户显式改选(首页 chip、新对话入口)与切换服务器(选择只对它所属的服务器生效)会改变它。
import { createSignal } from "solid-js"
import { createStore } from "solid-js/store"
import { pageWasReloaded } from "../reload-place-store"

export type WindowWorkspaceChoice = { serverKey: string; directory: string }
export type WindowWorkspacePlace = { home?: WindowWorkspaceChoice; sessions: Record<string, string> }
export type WindowWorkspace = {
  /** 首页 chip 的显式选择;undefined = 未显式选择(落默认对话目录,ADR-025 2026-07-28 修订不变) */
  homeChoice(): WindowWorkspaceChoice | undefined
  chooseHome(choice: WindowWorkspaceChoice | undefined): void
  /** 会话页:同一 sessionID 的最后一次已解析目录 */
  lastSessionDirectory(sessionID: string): string | undefined
  rememberSessionDirectory(sessionID: string, directory: string): void
}

const KEY = "codepuppy.window-workspace.v1"
const text = (value: unknown): value is string => typeof value === "string" && value !== ""

/** 上一页存下的东西逐项校验;坏的那一项丢掉,其余照用。 */
function parse(value: unknown): WindowWorkspacePlace {
  if (!value || typeof value !== "object" || Array.isArray(value)) return { sessions: {} }
  const raw = value as { home?: unknown; sessions?: unknown }
  const home = raw.home && typeof raw.home === "object" ? (raw.home as { serverKey?: unknown; directory?: unknown }) : undefined
  const sessions: Record<string, string> = {}
  if (raw.sessions && typeof raw.sessions === "object" && !Array.isArray(raw.sessions))
    for (const [id, directory] of Object.entries(raw.sessions)) if (text(id) && text(directory)) sessions[id] = directory
  return { ...(home && text(home.serverKey) && text(home.directory) ? { home: { serverKey: home.serverKey, directory: home.directory } } : {}), sessions }
}

export function createWindowWorkspace(input: { seed?: unknown; persist: (place: WindowWorkspacePlace) => void }): WindowWorkspace {
  const initial = parse(input.seed)
  const [home, setHome] = createSignal<WindowWorkspaceChoice | undefined>(initial.home)
  const [sessions, setSessions] = createStore<Record<string, string>>(initial.sessions)
  const save = () => input.persist({ ...(home() ? { home: home() } : {}), sessions: { ...sessions } })
  return {
    homeChoice: home,
    chooseHome(choice) {
      setHome(choice ? { serverKey: choice.serverKey, directory: choice.directory } : undefined)
      save()
    },
    lastSessionDirectory: (sessionID) => sessions[sessionID],
    rememberSessionDirectory(sessionID, directory) {
      if (sessions[sessionID] === directory) return
      setSessions(sessionID, directory)
      save()
    },
  }
}

let shared: WindowWorkspace | undefined

/** 本窗口的那一份(第一次用到时从重载前的位置读回)。 */
export function useWindowWorkspace(): WindowWorkspace {
  return (shared ??= createWindowWorkspace({
    seed: pageWasReloaded() ? readSaved() : undefined,
    persist: (place) => {
      try {
        sessionStorage.setItem(KEY, JSON.stringify(place))
      } catch {
        // 存不下只是重载后回不到原来的选择,不影响当前页面。
      }
    },
  }))
}

/**
 * 测试用:丢掉本窗口那一份,下一次 useWindowWorkspace() 从空状态重建。同一个测试进程里的多条用例共用一个「窗口」,
 * 不重置的话前一条用例在首页 chip 里的显式选择会留给后面的用例(与 resetWorkspaceWritableForTests 同一类)。
 */
export function resetWindowWorkspaceForTests(): void {
  shared = undefined
  try {
    sessionStorage.removeItem(KEY)
  } catch {
    // 没有 sessionStorage 的环境里本来就没存下什么。
  }
}

function readSaved(): unknown {
  try {
    return JSON.parse(sessionStorage.getItem(KEY) ?? "null")
  } catch {
    return undefined
  }
}
