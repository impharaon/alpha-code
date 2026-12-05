// Slice 2c(#1910,ADR-056 决定 2「tabs」):窗口级的会话/草稿页签。
//
// 取代冻结包 `context/tabs.tsx` 的数据面:页签是 `session`(某服务器上的一个会话)或 `draft`(尚未发出的新对话,
// 带目标服务器与目录)。导航不在这里:`newDraft` 只返回新页签,由外壳决定跳转。持久化只存这份数组的 JSON
// (宿主存储 `opencode.global.dat` 的 `tabs` 键),读回时逐项校验,坏项丢弃。
//
// 存在哪是 main 的输入:进程围栏的工作区清单(main/process-fence-workspaces.ts)只认这个文件的这个键;草稿与会话页签都带
// 目录,main 才拿得到「开着哪些项目」。旧版本写在同一个键里的页签形状(会话页签无目录,目录在 `tabs.info`)main 照旧读。
// 当前看着的页签记在同一个文件的 `tabs.recent`(`{ key: tabKey }`):main 的模型目录探针与工作区围栏把它当作首屏目录。
import { createContext, createSignal, useContext, type Accessor, type ParentProps } from "solid-js"
import type { PlatformStorage } from "../services/platform"

export type SessionTab = { type: "session"; server: string; sessionId: string; directory?: string }
export type DraftTab = { type: "draft"; draftID: string; server: string; directory: string; worktree?: string }
export type Tab = SessionTab | DraftTab

export const TABS_STORAGE = { bucket: "opencode.global.dat", key: "tabs", recentKey: "tabs.recent" } as const

export const tabKey = (tab: Tab) => (tab.type === "draft" ? `draft:${tab.draftID}` : `${tab.server}\n${tab.sessionId}`)

const isString = (value: unknown): value is string => typeof value === "string" && value.length > 0

/** 读回的 JSON → 页签数组;非数组整体作空,坏项与重复项丢弃。 */
export function parseTabs(raw: string | null | undefined): Tab[] {
  if (!raw) return []
  let value: unknown
  try {
    value = JSON.parse(raw)
  } catch {
    return []
  }
  if (!Array.isArray(value)) return []
  const seen = new Set<string>()
  const out: Tab[] = []
  for (const item of value as Record<string, unknown>[]) {
    if (!item || typeof item !== "object") continue
    const tab: Tab | undefined =
      item.type === "session" && isString(item.server) && isString(item.sessionId)
        ? { type: "session", server: item.server, sessionId: item.sessionId, ...(isString(item.directory) ? { directory: item.directory } : {}) }
        : item.type === "draft" && isString(item.draftID) && isString(item.server) && typeof item.directory === "string"
          ? { type: "draft", draftID: item.draftID, server: item.server, directory: item.directory, ...(isString(item.worktree) ? { worktree: item.worktree } : {}) }
          : undefined
    if (!tab || seen.has(tabKey(tab))) continue
    seen.add(tabKey(tab))
    out.push(tab)
  }
  return out
}

export function addSessionTab(tabs: readonly Tab[], tab: Omit<SessionTab, "type">): Tab[] {
  const next: SessionTab = { type: "session", ...tab }
  return tabs.some((item) => tabKey(item) === tabKey(next)) ? [...tabs] : [...tabs, next]
}

export function updateDraft(tabs: readonly Tab[], draftID: string, patch: Partial<Omit<DraftTab, "type" | "draftID">>): Tab[] {
  return tabs.map((tab) => (tab.type === "draft" && tab.draftID === draftID ? { ...tab, ...patch } : tab))
}

/** 草稿发出后原位换成会话页签(位置不变,目录随草稿带过去)。 */
export function promoteDraft(tabs: readonly Tab[], draftID: string, session: Omit<SessionTab, "type">): Tab[] {
  return tabs.map((tab) => (tab.type === "draft" && tab.draftID === draftID ? { type: "session", directory: tab.directory, ...session } : tab))
}

export function removeServerTabs(tabs: readonly Tab[], server: string): Tab[] {
  return tabs.filter((tab) => tab.server !== server)
}

export type TabsState = {
  ready: Accessor<boolean>
  all: Accessor<readonly Tab[]>
  draft(draftID: string): DraftTab | undefined
  newDraft(draft: Omit<DraftTab, "type" | "draftID">): DraftTab
  updateDraft(draftID: string, patch: Partial<Omit<DraftTab, "type" | "draftID">>): void
  promoteDraft(draftID: string, session: Omit<SessionTab, "type">): void
  addSessionTab(tab: Omit<SessionTab, "type">): void
  removeTab(key: string): void
  removeServer(server: string): void
  /** 当前看着的页签(写进 `tabs.recent`;同一个页签不重复写)。 */
  markRecent(tab: Tab): void
}

/** 组件外可用的页签状态(Provider 与测试共用)。读回之前的改动叠在读回结果之上,不丢。 */
export function createTabsState(storage: PlatformStorage, newID: () => string = () => crypto.randomUUID()): TabsState {
  const [all, setAll] = createSignal<readonly Tab[]>([])
  const [ready, setReady] = createSignal(false)
  const pending: ((tabs: readonly Tab[]) => Tab[])[] = []
  const commit = (change: (tabs: readonly Tab[]) => Tab[]) => {
    if (!ready()) pending.push(change)
    const next = change(all())
    setAll(next)
    if (ready()) void storage.setItem(TABS_STORAGE.key, JSON.stringify(next))
  }
  /** 读回(或读失败)之后:把读回之前的改动叠上去;有这种改动就立刻写回(冷启动深链打开的页签不只活在内存里)。 */
  const settle = (loaded: readonly Tab[]) => {
    const changed = pending.length > 0
    for (const change of pending.splice(0)) loaded = change(loaded)
    setAll(loaded)
    setReady(true)
    if (changed) void storage.setItem(TABS_STORAGE.key, JSON.stringify(loaded))
  }
  void storage.getItem(TABS_STORAGE.key).then(
    (raw) => settle(parseTabs(raw)),
    () => settle([]),
  )
  let recent: string | undefined
  return {
    ready,
    all,
    draft: (draftID) => all().find((tab): tab is DraftTab => tab.type === "draft" && tab.draftID === draftID),
    newDraft(draft) {
      const tab: DraftTab = { type: "draft", draftID: newID(), ...draft }
      commit((tabs) => [...tabs, tab])
      return tab
    },
    updateDraft: (draftID, patch) => commit((tabs) => updateDraft(tabs, draftID, patch)),
    promoteDraft: (draftID, session) => commit((tabs) => promoteDraft(tabs, draftID, session)),
    addSessionTab: (tab) => commit((tabs) => addSessionTab(tabs, tab)),
    removeTab: (key) => commit((tabs) => tabs.filter((tab) => tabKey(tab) !== key)),
    removeServer: (server) => commit((tabs) => removeServerTabs(tabs, server)),
    markRecent(tab) {
      const key = tabKey(tab)
      if (key === recent) return
      recent = key
      void storage.setItem(TABS_STORAGE.recentKey, JSON.stringify({ key }))
    },
  }
}

const TabsContext = createContext<TabsState>()

export function TabsProvider(props: ParentProps<{ storage: PlatformStorage }>) {
  return <TabsContext.Provider value={createTabsState(props.storage)}>{props.children}</TabsContext.Provider>
}

export function useTabs(): TabsState {
  const tabs = useContext(TabsContext)
  if (!tabs) throw new Error("useTabs must be used within TabsProvider")
  return tabs
}
