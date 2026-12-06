// ⌘K 的纯逻辑(#1911 3A,AC-13):把各来源的结果按查询打分、分组、截断,并切出高亮片段。
// 不持有任何来源数据 —— 会话、文件、扩展、设置、操作都由外壳以 `PaletteSource` 传入。
import type { IconName } from "../../design-system"

export type PaletteGroup = "设置" | "对话" | "项目文件" | "扩展" | "快捷操作"

/** 分组的显示顺序(与已批样张 #command-palette 一致):空查询按它排组,有查询时同分的组按它排。 */
export const GROUP_ORDER: readonly PaletteGroup[] = ["设置", "对话", "项目文件", "扩展", "快捷操作"]

export type PaletteItem = {
  id: string
  group: PaletteGroup
  label: string
  /** 第二行灰字:所在项目、设置位置等。 */
  sub?: string
  /** 行尾:时间、回车后会发生什么。 */
  end?: string
  icon?: IconName
  /** 不显示但参与匹配的词。 */
  keywords?: readonly string[]
  /** 执行后自己把焦点交给目标(如打开会话后的输入框):面板关闭时不把焦点还给打开前的位置。 */
  claimsFocus?: true
  run: () => void
}

export type PaletteSource = {
  group: PaletteGroup
  /** 同步来源:每次输入都在本地过滤。 */
  items?: () => readonly PaletteItem[]
  /** 异步来源(如项目文件):输入稳定后查询,已按相关度返回,不再本地过滤。 */
  search?: (query: string, signal: AbortSignal) => Promise<readonly PaletteItem[]>
}

/** 每组最多显示几条(空查询时更少,给每组留位置)。 */
export const GROUP_LIMIT = 6
export const EMPTY_QUERY_LIMIT = 4

const normalize = (value: string) => value.toLowerCase().normalize("NFKC")

/**
 * 匹配分:完全相等 > 前缀 > 词首 > 包含 > 子序列;不匹配返回 0。空查询给 1(全部可见,按来源顺序)。
 */
export function matchScore(query: string, item: Pick<PaletteItem, "label" | "keywords" | "sub">): number {
  const q = normalize(query.trim())
  if (!q) return 1
  let best = 0
  const fields = [item.label, ...(item.keywords ?? []), item.sub ?? ""]
  fields.forEach((field, index) => {
    const text = normalize(field)
    if (!text) return
    const weight = index === 0 ? 1 : 0.6
    let score = 0
    if (text === q) score = 100
    else if (text.startsWith(q)) score = 80
    else if (new RegExp(`(^|[\\s/._-])${escapeRegExp(q)}`).test(text)) score = 60
    else if (text.includes(q)) score = 40
    else if (isSubsequence(q, text)) score = 10
    best = Math.max(best, score * weight)
  })
  return best
}

function escapeRegExp(value: string) {
  return value.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")
}

function isSubsequence(needle: string, haystack: string) {
  let at = 0
  for (const char of haystack) if (char === needle[at]) at += 1
  return at === needle.length
}

export type RankedGroup = { group: PaletteGroup; items: PaletteItem[] }

/**
 * 本地过滤 + 排序 + 分组截断;`remote` 是异步来源已经返回的结果(按组,组内保留来源给的顺序)。
 * 有查询时组按「组内显示出来的最高分」降序排,同分按 `GROUP_ORDER`;异步结果用同一个 `matchScore` 参与组排序。
 * 默认高亮是第一项 —— 完全相同的会话标题因此排在最前(#1959)。空查询仍按 `GROUP_ORDER`。
 */
export function rankItems(query: string, local: readonly PaletteItem[], remote: readonly PaletteItem[] = []): RankedGroup[] {
  const limit = query.trim() ? GROUP_LIMIT : EMPTY_QUERY_LIMIT
  const scored = local
    .map((item, index) => ({ item, index, score: matchScore(query, item) }))
    .filter((entry) => entry.score > 0)
    .sort((a, b) => b.score - a.score || a.index - b.index)
    .map((entry) => entry.item)
  const groups = GROUP_ORDER.map((group) => ({
    group,
    items: [...scored.filter((item) => item.group === group), ...remote.filter((item) => item.group === group)].slice(0, limit),
  })).filter((entry) => entry.items.length > 0)
  if (!query.trim()) return groups
  return groups
    .map((entry, order) => ({ entry, order, best: Math.max(...entry.items.map((item) => matchScore(query, item))) }))
    .sort((a, b) => b.best - a.best || a.order - b.order)
    .map(({ entry }) => entry)
}

/** 高亮:label 里第一处与查询相同的片段标成 mark(不区分大小写);没有连续命中就整段不标。 */
export function highlight(label: string, query: string): Array<{ text: string; mark: boolean }> {
  const q = query.trim()
  if (!q) return [{ text: label, mark: false }]
  const at = normalize(label).indexOf(normalize(q))
  if (at < 0) return [{ text: label, mark: false }]
  return [
    { text: label.slice(0, at), mark: false },
    { text: label.slice(at, at + q.length), mark: true },
    { text: label.slice(at + q.length), mark: false },
  ].filter((part) => part.text.length > 0)
}

/** 结果里的上下移动:越界回绕。 */
export function moveActive(current: number, delta: number, count: number): number {
  if (count === 0) return -1
  if (current < 0) return delta > 0 ? 0 : count - 1
  return (current + delta + count) % count
}
