import { describe, expect, test } from "bun:test"
import { EMPTY_QUERY_LIMIT, GROUP_LIMIT, GROUP_ORDER, highlight, matchScore, moveActive, rankItems, type PaletteItem } from "./search"

const item = (id: string, group: PaletteItem["group"], label: string, extra: Partial<PaletteItem> = {}): PaletteItem => ({
  id,
  group,
  label,
  run: () => {},
  ...extra,
})

describe("command palette ranking", () => {
  test("exact > prefix > word start > contains > subsequence; no match is 0", () => {
    const score = (label: string) => matchScore("git", { label })
    expect(score("git")).toBeGreaterThan(score("github"))
    expect(score("github")).toBeGreaterThan(score("push to git"))
    expect(score("push to git")).toBeGreaterThan(score("legit"))
    expect(score("legit")).toBeGreaterThan(score("go into tests"))
    expect(score("xyz")).toBe(0)
  })

  test("keywords and the second line match with less weight than the label", () => {
    expect(matchScore("主题", { label: "外观", keywords: ["主题"] })).toBeGreaterThan(0)
    expect(matchScore("主题", { label: "主题" })).toBeGreaterThan(matchScore("主题", { label: "外观", keywords: ["主题"] }))
  })

  test("groups come out in the approved order, unmatched items drop, and each group is capped", () => {
    const local = [
      ...Array.from({ length: 9 }, (_, i) => item(`s${i}`, "对话", `会话 ${i}`)),
      item("set", "设置", "会话通知"),
      item("ext", "扩展", "无关"),
    ]
    const ranked = rankItems("会话", local)
    expect(ranked.map((entry) => entry.group)).toEqual(["设置", "对话"])
    expect(ranked[1]!.items).toHaveLength(GROUP_LIMIT)
    expect(GROUP_ORDER[0]).toBe("设置")
  })

  test("a non-empty query orders groups by their best match, ties keep the approved order; an exact session title comes first (#1959)", () => {
    const local = [
      item("set", "设置", "对话", { keywords: ["新对话"] }),
      item("ses", "对话", "新对话"),
      item("cmd", "快捷操作", "新建对话"),
    ]
    const ranked = rankItems("新对话", local)
    expect(ranked.map((entry) => entry.group)).toEqual(["对话", "设置", "快捷操作"])
    // 默认高亮是第一项:完全相同的会话标题。
    expect(ranked[0]!.items[0]!.id).toBe("ses")

    const tied = rankItems("git", [item("set", "设置", "github"), item("cmd", "快捷操作", "git"), item("ext", "扩展", "git")])
    expect(tied.map((entry) => entry.group)).toEqual(["扩展", "快捷操作", "设置"])

    // 空查询仍按固定组序。
    expect(rankItems("", local).map((entry) => entry.group)).toEqual(["设置", "对话", "快捷操作"])
  })

  test("remote results take part in group ordering by the same score and keep the source's order inside their group (#1959)", () => {
    const local = [item("ses", "对话", "readme 修订")]
    const remote = [item("f1", "项目文件", "readme-old.txt"), item("f2", "项目文件", "README")]
    const ranked = rankItems("readme", local, remote)
    expect(ranked.map((entry) => entry.group)).toEqual(["项目文件", "对话"])
    expect(ranked[0]!.items.map((entry) => entry.id)).toEqual(["f1", "f2"])
  })

  test("empty query shows every source in order with the smaller cap, and remote results append to their group", () => {
    const local = Array.from({ length: 9 }, (_, i) => item(`s${i}`, "对话", `会话 ${i}`))
    const ranked = rankItems("", local, [item("f", "项目文件", "src/app.ts")])
    expect(ranked[0]!.items.map((entry) => entry.id)).toEqual(["s0", "s1", "s2", "s3"].slice(0, EMPTY_QUERY_LIMIT))
    expect(ranked.map((entry) => entry.group)).toEqual(["对话", "项目文件"])
  })

  test("highlight marks the first case-insensitive hit; nothing marked without a contiguous hit", () => {
    expect(highlight("Open Settings", "set")).toEqual([
      { text: "Open ", mark: false },
      { text: "Set", mark: true },
      { text: "tings", mark: false },
    ])
    expect(highlight("Open Settings", "ost")).toEqual([{ text: "Open Settings", mark: false }])
  })

  test("arrow movement wraps both ways and reports -1 for an empty list", () => {
    expect(moveActive(-1, 1, 3)).toBe(0)
    expect(moveActive(-1, -1, 3)).toBe(2)
    expect(moveActive(2, 1, 3)).toBe(0)
    expect(moveActive(0, -1, 3)).toBe(2)
    expect(moveActive(0, 1, 0)).toBe(-1)
  })
})
