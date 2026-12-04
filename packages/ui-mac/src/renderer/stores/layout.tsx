// Slice 2c(#1910,ADR-056 决定 2「layout」):工作区布局里按会话记住的「已打开文件」页签。
//
// 取代冻结包 `context/layout.tsx` 中 ui-mac 实际消费的那一块(`useLayout().tabs(sessionKey)`:all / active / open /
// close / setActive)。右栏宽度与侧栏收起已有各自的权威(`codepuppy-ui/session-workspace/rail-width.ts`、
// `sidebar/sidebar-state.ts`),这里不再存第二份。持久化:宿主存储 `codepuppy.workspace.dat` 的 `file-tabs` 键,
// 一个以会话键为索引的 JSON 对象,读回逐项校验。
import { createContext, createSignal, useContext, type Accessor, type ParentProps } from "solid-js"
import type { PlatformStorage } from "../services/platform"

export type FileTabs = { all: readonly string[]; active?: string }

export const LAYOUT_STORAGE = { bucket: "codepuppy.workspace.dat", key: "file-tabs" } as const

const EMPTY: FileTabs = { all: [] }

/** 打开:不存在则追加,并设为当前。 */
export function openFileTab(state: FileTabs, path: string): FileTabs {
  return { all: state.all.includes(path) ? state.all : [...state.all, path], active: path }
}

/** 关闭:关的是当前页签时,当前改为右侧邻居,没有则左侧邻居。 */
export function closeFileTab(state: FileTabs, path: string): FileTabs {
  const index = state.all.indexOf(path)
  if (index < 0) return state
  const all = state.all.filter((item) => item !== path)
  if (state.active !== path) return { all, active: state.active }
  return { all, active: all[index] ?? all[index - 1] }
}

export function setActiveFileTab(state: FileTabs, path: string): FileTabs {
  return state.all.includes(path) ? { all: state.all, active: path } : state
}

export function parseFileTabs(raw: string | null | undefined): Record<string, FileTabs> {
  if (!raw) return {}
  let value: unknown
  try {
    value = JSON.parse(raw)
  } catch {
    return {}
  }
  if (!value || typeof value !== "object" || Array.isArray(value)) return {}
  const out: Record<string, FileTabs> = {}
  for (const [key, entry] of Object.entries(value as Record<string, { all?: unknown; active?: unknown }>)) {
    if (!entry || !Array.isArray(entry.all)) continue
    const all = [...new Set(entry.all.filter((item): item is string => typeof item === "string" && item.length > 0))]
    if (all.length === 0) continue
    const active = typeof entry.active === "string" && all.includes(entry.active) ? entry.active : undefined
    out[key] = active ? { all, active } : { all }
  }
  return out
}

export type SessionFileTabs = {
  all: Accessor<readonly string[]>
  active: Accessor<string | undefined>
  open(path: string): void
  close(path: string): void
  setActive(path: string): void
}

export type LayoutState = {
  ready: Accessor<boolean>
  tabs(sessionKey: string | Accessor<string>): SessionFileTabs
}

export function createLayoutState(storage: PlatformStorage): LayoutState {
  const [store, setStore] = createSignal<Record<string, FileTabs>>({})
  const [ready, setReady] = createSignal(false)
  const pending: ((all: Record<string, FileTabs>) => Record<string, FileTabs>)[] = []
  const commit = (change: (all: Record<string, FileTabs>) => Record<string, FileTabs>) => {
    if (!ready()) pending.push(change)
    const next = change(store())
    setStore(next)
    if (ready()) void storage.setItem(LAYOUT_STORAGE.key, JSON.stringify(next))
  }
  void storage.getItem(LAYOUT_STORAGE.key).then(
    (raw) => {
      let loaded = parseFileTabs(raw)
      for (const change of pending.splice(0)) loaded = change(loaded)
      setStore(loaded)
      setReady(true)
    },
    () => setReady(true),
  )
  const update = (key: string, change: (state: FileTabs) => FileTabs) =>
    commit((all) => {
      const next = change(all[key] ?? EMPTY)
      const rest = { ...all }
      if (next.all.length === 0) delete rest[key]
      else rest[key] = next
      return rest
    })
  return {
    ready,
    tabs(sessionKey) {
      const key = typeof sessionKey === "function" ? sessionKey : () => sessionKey
      return {
        all: () => (store()[key()] ?? EMPTY).all,
        active: () => (store()[key()] ?? EMPTY).active,
        open: (path) => update(key(), (state) => openFileTab(state, path)),
        close: (path) => update(key(), (state) => closeFileTab(state, path)),
        setActive: (path) => update(key(), (state) => setActiveFileTab(state, path)),
      }
    },
  }
}

const LayoutContext = createContext<LayoutState>()

export function LayoutProvider(props: ParentProps<{ storage: PlatformStorage }>) {
  return <LayoutContext.Provider value={createLayoutState(props.storage)}>{props.children}</LayoutContext.Provider>
}

export function useLayout(): LayoutState {
  const layout = useContext(LayoutContext)
  if (!layout) throw new Error("useLayout must be used within LayoutProvider")
  return layout
}
