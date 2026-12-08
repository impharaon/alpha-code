// #1550 AC1 —— 三档运行权限在输入框入口、权限菜单、菜单选中态用同一种颜色。
//
// 改前的树:入口 `allow` = --a-warning(黄)、`ask` 落在 .a-chip 的中性色、`readonly` = --a-accent;
// 菜单选中态一律 `.a-pop-item.is-on { color: var(--a-accent) }`(home.css)—— 于是「全部批准」
// 入口黄、菜单里蓝。这里逐档逐位置读真 CSS,断言每一处都引用同一个 `--a-perm-<档>`。
import { describe, expect, test } from "bun:test"
import { join } from "node:path"

const dir = import.meta.dir
// #2000:「全部批准」(unsandboxed)与其它三档同一套着色,不再整颗铺红底(owner:「太醒目了,看起来太吓人了」)。
const MODES = ["allow", "ask", "readonly", "unsandboxed"] as const
const THEME_BLOCKS = [
  ":root",
  ':root[data-color-scheme="dark"]',
  ':root:not([data-color-scheme="light"]):not([data-color-scheme="dark"])',
] as const

type Rule = { selectors: string[]; body: string }

function rules(source: string): Rule[] {
  const css = source.replace(/\/\*[\s\S]*?\*\//g, "")
  return [...css.matchAll(/([^{}]+)\{([^{}]*)\}/g)].map((match) => ({
    selectors: match[1]!.split(",").map((selector) => selector.replace(/\s+/g, " ").trim()),
    body: match[2]!,
  }))
}

function colorOf(body: string) {
  return body.match(/(?:^|[;\s])color\s*:\s*([^;]+)/)?.[1]?.trim()
}

/** 每档必须被着色的位置:入口文字、入口图标、菜单行图标、选中行文字、选中行图标。 */
function slots(mode: string) {
  return [
    `.a-chip-perm[data-mode="${mode}"]`,
    `.a-chip-perm[data-mode="${mode}"] .a-ic`,
    `.a-pop-item[data-perm="${mode}"] .a-ic`,
    `.a-pop-item.is-on[data-perm="${mode}"]`,
    `.a-pop-item.is-on[data-perm="${mode}"] .a-ic`,
  ]
}

async function styleRules() {
  const files = ["codepuppy-composer.css", "home.css"]
  return (await Promise.all(files.map((file) => Bun.file(join(dir, file)).text()))).flatMap(rules)
}

describe("#1550 AC1 permission tier colors", () => {
  test("every position of a tier references that tier's one token", async () => {
    const all = await styleRules()
    for (const mode of MODES) {
      for (const slot of slots(mode)) {
        const colors = all.filter((rule) => rule.selectors.includes(slot)).map((rule) => colorOf(rule.body))
        expect({ slot, colors }).toEqual({ slot, colors: [`var(--a-perm-${mode})`] })
      }
      // 任何一条按档位选中的规则都不许带第二种颜色(防止旁路再写一条 data-mode 覆盖)。
      const stray = all
        .filter((rule) => rule.selectors.some((s) => s.includes(`data-mode="${mode}"`) || s.includes(`data-perm="${mode}"`)))
        .map((rule) => colorOf(rule.body))
        .filter((color) => color !== undefined && color !== `var(--a-perm-${mode})`)
      expect({ mode, stray }).toEqual({ mode, stray: [] })
    }
  })

  test("while an approval is pending the chip keeps its tier color — no amber, no override", async () => {
    // owner 2026-10-30「一档一色」推翻了 2026-07-25 #619 的 `.a-comp[data-approval] .a-chip-perm { color: var(--a-warning) }`:
    // 那条规则让「全部批准」在挂起时变黄。等待审批由审批卡表达,chip 只说当前是哪一档。
    const composer = await Bun.file(join(dir, "codepuppy-composer.tsx")).text()
    expect(composer).toContain('data-approval={approvalPending() ? "" : undefined}') // 挂起态真实存在,本条不是空判
    const all = await styleRules()
    const onChip = all.filter((rule) => rule.selectors.some((s) => s.includes(".a-chip-perm")))
    const pendingOverrides = onChip.filter((rule) => rule.selectors.some((s) => s.includes("data-approval")))
    expect(pendingOverrides.map((rule) => rule.selectors.join(", "))).toEqual([])
    expect(onChip.filter((rule) => rule.body.includes("--a-warning")).map((rule) => rule.selectors.join(", "))).toEqual([])
  })

  test("#2000 no tier paints a fill or swaps in a warning icon — 全部批准 looks like the other tiers", async () => {
    const all = await styleRules()
    const filled = all
      .filter((rule) => rule.selectors.some((s) => s.includes(".a-chip-perm") || s.includes(".a-perm-confirm") || s.includes('data-perm="unsandboxed"')))
      .filter((rule) => /(?:^|[;\s])background(?:-color)?\s*:/.test(rule.body))
      .map((rule) => rule.selectors.join(", "))
    expect(filled).toEqual([])
    const source = await Bun.file(join(dir, "codepuppy-composer.tsx")).text()
    expect(source).not.toContain("data-perm-warning")
    expect(source).not.toContain("a-perm-confirm")
  })

  test("the chip and menu rows carry the attributes those selectors key on", async () => {
    const source = await Bun.file(join(dir, "codepuppy-composer.tsx")).text()
    expect(source).toContain('class="a-chip a-chip-perm"')
    expect(source).toContain("data-mode={composerPerm()}")
    expect(source).toContain("data-perm={mode}")
  })

  test("each tier token is a measurable color in every theme block, distinct per tier, never the warning amber", async () => {
    const tokens = rules(await Bun.file(join(dir, "../design-system/tokens.css")).text())
    const block = (selector: string) => {
      const values = new Map<string, string>()
      for (const rule of tokens.filter((r) => r.selectors.includes(selector)))
        for (const m of rule.body.matchAll(/(--[a-z0-9-]+)\s*:\s*([^;]+)/gi)) values.set(m[1]!, m[2]!.trim())
      return values
    }
    const light = block(":root")
    for (const selector of THEME_BLOCKS) {
      const values = new Map([...light, ...block(selector)])
      const tiers = MODES.map((mode) => values.get(`--a-perm-${mode}`))
      for (const value of tiers) expect(value).toMatch(/^#[0-9a-f]{6}$/i)
      expect(new Set(tiers).size).toBe(MODES.length)
      expect(tiers).not.toContain(values.get("--a-warning"))
    }
  })
})
