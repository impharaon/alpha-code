// Persisted UI state for the alpha sidebar: whether the whole sidebar is shown, how wide it is, and
// which projects are collapsed. Stored in localStorage (synchronous, available before first paint)
// under the `codepuppy.sidebar.*` namespace. These are plain Solid atoms — one sidebar per window, so
// module-level singletons are the simplest correct model (each renderer process is one window).

import { createSignal } from "solid-js"
import { RAIL_MIN_WIDTH, SESSION_MIN_WIDTH } from "../codepuppy-ui/session-workspace/rail-width"

const COLLAPSED_KEY = "codepuppy.sidebar.collapsed"
// Only the #1569 legacy migration below names this key; nothing reads it (#1927 replaced the
// unused "expanded" set with the collapsed set, old key not read or migrated).
const EXPANDED_KEY = "codepuppy.sidebar.expanded"
const COLLAPSED_PROJECTS_KEY = "codepuppy.sidebar.collapsedProjects"
const WIDTH_KEY = "codepuppy.sidebar.width"
const HIDDEN_KEY = "codepuppy.sidebar.hidden"
const VIEWED_KEY = "codepuppy.sidebar.viewed"

// #1569 AC1(R5):升级前侧栏状态存在旧名键下。首读之前复制到新名并删旧(新键已在则留新删旧);不进升级迁移日志,
// 装回 0.1.24 只会丢侧栏展开 / 未读水位。旧名常量只为识别它们(例外登记表 migration-source)。
const LEGACY_SIDEBAR_KEYS: ReadonlyArray<readonly [string, string]> = [
  ["alpha.sidebar.collapsed", COLLAPSED_KEY],
  ["alpha.sidebar.expanded", EXPANDED_KEY],
  ["alpha.sidebar.hidden", HIDDEN_KEY],
  ["alpha.sidebar.viewed", VIEWED_KEY],
]

export function migrateLegacyStorageKeys(
  storage: Pick<Storage, "getItem" | "setItem" | "removeItem">,
  pairs: ReadonlyArray<readonly [string, string]> = LEGACY_SIDEBAR_KEYS,
): void {
  for (const [from, to] of pairs) {
    const value = storage.getItem(from)
    if (value === null) continue
    if (storage.getItem(to) === null) storage.setItem(to, value)
    storage.removeItem(from)
  }
}

try {
  migrateLegacyStorageKeys(localStorage)
} catch {}

function readBool(key: string, fallback: boolean): boolean {
  try {
    const raw = localStorage.getItem(key)
    if (raw === null) return fallback
    return raw === "1" || raw === "true"
  } catch {
    return fallback
  }
}

function readSet(key: string): Set<string> {
  try {
    const raw = localStorage.getItem(key)
    if (!raw) return new Set()
    const parsed = JSON.parse(raw)
    return Array.isArray(parsed) ? new Set(parsed.filter((x): x is string => typeof x === "string")) : new Set()
  } catch {
    return new Set()
  }
}

function readMap(key: string): Record<string, number> {
  try {
    const raw = localStorage.getItem(key)
    if (!raw) return {}
    const parsed = JSON.parse(raw)
    return parsed && typeof parsed === "object" && !Array.isArray(parsed) ? (parsed as Record<string, number>) : {}
  } catch {
    return {}
  }
}

function write(key: string, value: string) {
  try {
    localStorage.setItem(key, value)
  } catch {}
}

// Sidebar visibility has two independent inputs:
//  - `userCollapsed` (persisted): the manual preference set by the toggle button.
//  - `autoCollapsed` (transient, NEVER persisted): a width-driven override from the responsive
//    auto-collapse. It must reverse when the window widens again — otherwise a narrow→wide resize
//    would strand the sidebar hidden (and with it ALPHA CODE + the project list). Keeping it out of
//    localStorage also means a relaunch always restores the user's real preference.
// Default: sidebar shown (the whole point of the redesign is a fixed left sidebar).
const [userCollapsed, setUserCollapsedSignal] = createSignal(readBool(COLLAPSED_KEY, false))
const [autoCollapsed, setAutoCollapsedSignal] = createSignal(false)
const [collapsedProjects, setCollapsedProjectsSignal] = createSignal(readSet(COLLAPSED_PROJECTS_KEY))
// Projects the user has archived/removed from the sidebar. opencode has no server-side concept
// of deleting a project (only project.update for name/icon; a project row persists forever once
// its first session exists), so "归档/移除" is necessarily a sidebar-local hide: a persisted set
// of worktrees we filter out of the rendered list. Both menu actions land here.
const [hidden, setHiddenSignal] = createSignal(readSet(HIDDEN_KEY))
// Per-session "last viewed" watermark: the session's `updated` timestamp the last time the user had
// it open. A session shows an unread dot when its `updated` has advanced past this — i.e. an agent
// produced new activity while the user was looking elsewhere. Persisted so it survives relaunch.
const [viewed, setViewedSignal] = createSignal<Record<string, number>>(readMap(VIEWED_KEY))

// Effective visibility: hidden if the user collapsed it OR the responsive override is active.
// `fold = false` reads the user's preference alone: the override folds the sidebar beside the chat mode's
// session column only (#2000); settings and the hub navigate by their sidebar.
export function sidebarCollapsed(fold = true) {
  return userCollapsed() || (fold && autoCollapsed())
}

/** Whether the transient width-driven override is folding the sidebar now. */
export const sidebarAutoCollapsed = () => autoCollapsed()

// Manual collapse/expand (persisted). Clears the transient override so a deliberate choice wins.
export function setSidebarCollapsed(value: boolean) {
  setAutoCollapsedSignal(false)
  setUserCollapsedSignal(value)
  write(COLLAPSED_KEY, value ? "1" : "0")
}

/** Flips what the user sees: `fold` as in `sidebarCollapsed`. */
export function toggleSidebar(fold = true) {
  setSidebarCollapsed(!sidebarCollapsed(fold))
}

// Width-driven override (transient, never persisted): set true to fold on a narrow window, false to
// restore when it widens. The user's persisted preference underneath is left untouched, so manual
// collapse stays collapsed and manual-open returns when the override clears.
export function setSidebarAutoCollapsed(value: boolean) {
  setAutoCollapsedSignal(value)
}

// ── Width (#1927, DESIGN-v033-shell-layout-a11y §4.8) ───────────────────────────────────────────
// Per window: this signal belongs to the renderer process, never synced through `storage` events, so
// dragging in one window does not move another. Storage keeps only the last committed value, as the
// seed for new windows and relaunches. Two clamps: storage clamps the floor only (a narrow window
// never rewrites the user's choice); the displayed width converges onto the window's ceiling.
export const SIDEBAR_MIN_WIDTH = 200
export const SIDEBAR_DEFAULT_WIDTH = 248
/** `--a-rail-w`: the narrow module rail left of the sidebar. */
const NARROW_RAIL_WIDTH = 48

function readWidth(): number {
  try {
    const raw = localStorage.getItem(WIDTH_KEY)
    const value = raw ? Number(raw) : Number.NaN
    return Number.isFinite(value) ? Math.max(SIDEBAR_MIN_WIDTH, Math.round(value)) : SIDEBAR_DEFAULT_WIDTH
  } catch {
    return SIDEBAR_DEFAULT_WIDTH
  }
}

const [storedWidth, setStoredWidth] = createSignal(readWidth())
const [windowWidth, setWindowWidth] = createSignal(typeof window === "undefined" ? Number.POSITIVE_INFINITY : window.innerWidth)
if (typeof window !== "undefined") window.addEventListener("resize", () => setWindowWidth(window.innerWidth))

/** This window's width (updated on resize). */
export const viewportWidth = () => windowWidth()

/** The widest the sidebar may display in a window this wide: the session column keeps its minimum. */
export function sidebarMaxWidth(viewport: number = windowWidth()): number {
  return Math.max(SIDEBAR_MIN_WIDTH, viewport - NARROW_RAIL_WIDTH - SESSION_MIN_WIDTH)
}

/** The displayed width: the user's width, converged onto this window's ceiling. */
export function sidebarWidth(viewport: number = windowWidth()): number {
  return Math.min(storedWidth(), sidebarMaxWidth(viewport))
}

/** Live (while dragging): this window only, not written to storage. */
export function setSidebarWidth(width: number) {
  setStoredWidth(Math.max(SIDEBAR_MIN_WIDTH, Math.round(width)))
}

// ── Room for the columns (#2000) ─────────────────────────────────────────────────────────────────
// The session column keeps SESSION_MIN_WIDTH. right-panel-state folds and unfolds the right rail and the
// sidebar against these two measures (both through their transient overrides).

/** The sidebar fits: the window minus the narrow rail and the session column's minimum leaves its minimum width. */
export function sidebarFits(viewport: number = windowWidth()): boolean {
  return viewport - NARROW_RAIL_WIDTH - SESSION_MIN_WIDTH >= SIDEBAR_MIN_WIDTH
}

/** The right rail fits: the window minus the narrow rail, the sidebar (when `withSidebar`) and the session column's minimum leaves its minimum width. */
export function railFits(withSidebar: boolean = !sidebarCollapsed(), viewport: number = windowWidth()): boolean {
  return viewport - NARROW_RAIL_WIDTH - (withSidebar ? sidebarWidth(viewport) : 0) - SESSION_MIN_WIDTH >= RAIL_MIN_WIDTH
}

/** On release / per key: also the seed for new windows and relaunches. */
export function commitSidebarWidth(width: number) {
  setSidebarWidth(width)
  write(WIDTH_KEY, String(storedWidth()))
}

// ── Collapsed projects (#1927): default all expanded ────────────────────────────────────────────
export function isProjectCollapsed(worktree: string) {
  return collapsedProjects().has(worktree)
}

export function setProjectCollapsed(worktree: string, value: boolean) {
  setCollapsedProjectsSignal((prev) => {
    if (prev.has(worktree) === value) return prev
    const next = new Set(prev)
    if (value) next.add(worktree)
    else next.delete(worktree)
    write(COLLAPSED_PROJECTS_KEY, JSON.stringify([...next]))
    return next
  })
}

export function isProjectHidden(worktree: string) {
  return hidden().has(worktree)
}

/** Reactive accessor for the set of hidden worktrees (so the UI can offer a way to restore them). */
export function hiddenProjects() {
  return hidden()
}

/** Restore every archived/removed project (un-hide all). Archiving must be reversible. */
export function clearHiddenProjects() {
  setHiddenSignal((prev) => {
    if (prev.size === 0) return prev
    write(HIDDEN_KEY, JSON.stringify([]))
    return new Set<string>()
  })
}

// A session is unread when its activity advanced past the last view. Only sessions seen at least
// once can be unread — otherwise the whole list would light up on first launch (we'd have no
// watermark to compare against). The active session is continuously re-marked viewed by the sidebar.
export function isSessionUnread(id: string, updated: number): boolean {
  const v = viewed()
  return id in v && updated > v[id]
}

export function markSessionViewed(id: string, updated: number) {
  setViewedSignal((prev) => {
    if (prev[id] === updated) return prev
    const next = { ...prev, [id]: updated }
    write(VIEWED_KEY, JSON.stringify(next))
    return next
  })
}

export function hideProject(worktree: string) {
  setHiddenSignal((prev) => {
    if (prev.has(worktree)) return prev
    const next = new Set(prev)
    next.add(worktree)
    write(HIDDEN_KEY, JSON.stringify([...next]))
    return next
  })
}

export function unhideProject(worktree: string) {
  setHiddenSignal((prev) => {
    if (!prev.has(worktree)) return prev
    const next = new Set(prev)
    next.delete(worktree)
    write(HIDDEN_KEY, JSON.stringify([...next]))
    return next
  })
}
