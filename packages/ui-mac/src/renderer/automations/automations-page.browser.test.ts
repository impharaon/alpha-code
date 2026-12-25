import { afterAll, beforeAll, expect, test } from "bun:test"
import { existsSync } from "node:fs"
import { tmpdir } from "node:os"
import { join, resolve } from "node:path"
import { chromium, type Browser, type Page } from "playwright-core"
import { createServer, type ViteDevServer } from "vite"

// #shell-automations(v0.3.2 样张)的新建表单与任务详情在真浏览器里的版式。挂的是 test-visual/pages.tsx 的 automation /
// automations-sidebar 场景:生产 AutomationsPage / AutomationsSidebar + 生产 CSS,只桩任务清单与 IPC。
// 控件是否挤在一行、文字读不读得全、动作在不在右边,happy-dom 都量不出来,只能在真浏览器里看。
const HARNESS = [resolve(import.meta.dir, "../../../test-visual/pages.vite.config.ts"), resolve(import.meta.dir, "../../../test-visual/pages.tsx")]
let browser: Browser
let server: ViteDevServer
let base: string

beforeAll(async () => {
  // 场景与外壳源码:写成字面路径,改它们时 affected-tests 会选中本文件。
  for (const file of HARNESS) if (!existsSync(file)) throw new Error(`场景文件不在:${file}`)
  server = await createServer({
    configFile: HARNESS[0],
    // 与 test-visual/vite.config.ts 同一个依赖缓存目录:真浏览器文件并行跑时不争 packages/ui-mac/node_modules/.vite。
    cacheDir: join(tmpdir(), "vite-browser"),
    envFile: false,
    logLevel: "error",
    server: { port: 0, strictPort: false },
  })
  await server.listen()
  base = server.resolvedUrls!.local[0]!
  browser = await chromium.launch({
    executablePath:
      process.env.CHROMIUM_PATH ??
      (process.platform === "darwin" ? "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome" : undefined),
  })
}, 180_000)

afterAll(async () => {
  await browser?.close()
  await server?.close()
})

async function openScene(page: Page, scene: "automation" | "automations-sidebar") {
  await page.goto(`${base}pages.html?scene=${scene}`, { waitUntil: "networkidle" })
  await page.waitForFunction(() => (window as unknown as { __harnessReady?: boolean }).__harnessReady === true)
}

type Box = { left: number; right: number; top: number; bottom: number; width: number; height: number }
const middle = (box: Box) => (box.top + box.bottom) / 2

test("#shell-automations 任务详情:页头动作同一行靠右;三个关键数字一行;运行表四列读得全;「立即运行」只跑一次", async () => {
  const page = await browser.newPage({ viewport: { width: 1280, height: 800 }, locale: "zh-CN" })
  try {
    await openScene(page, "automation")
    const detail = page.locator("[data-automation-detail='a1']")
    await detail.locator("tbody tr").nth(2).waitFor()
    const layout = await detail.evaluate((root) => {
      const box = (el: Element | null) => {
        const r = el!.getBoundingClientRect()
        return { left: r.left, right: r.right, top: r.top, bottom: r.bottom, width: r.width, height: r.height }
      }
      const clipped = (el: Element) => (el as HTMLElement).scrollWidth > (el as HTMLElement).clientWidth + 0.5
      const header = root.querySelector(".ui-entity")!
      return {
        header: box(header),
        title: box(header.querySelector("h2")),
        sub: [...header.querySelectorAll(".sub > span")].map((el) => box(el)),
        actions: [...header.querySelectorAll(".acts > *")].map((el) => ({ text: (el.textContent ?? "").trim(), box: box(el) })),
        kv: [...root.querySelectorAll(".ui-kv > div")].map((cell) => ({ label: cell.querySelector("dt")!.textContent, box: box(cell) })),
        heads: [...root.querySelectorAll("thead th")].map((th) => (th.textContent ?? "").trim()),
        cells: [...root.querySelectorAll("tbody tr:first-child td")].map((td) => ({ text: (td.textContent ?? "").trim(), clipped: clipped(td) })),
      }
    })
    // 页头:启用开关、立即运行、更多 在标题右侧同一行。
    expect(layout.actions.map((action) => action.text)).toEqual(["", "立即运行", ""])
    for (const action of layout.actions) {
      expect(action.box.left, "页头动作压在标题上").toBeGreaterThanOrEqual(layout.title.left)
      expect(Math.abs(middle(action.box) - middle(layout.actions[1]!.box)), "页头动作不在同一行").toBeLessThanOrEqual(2)
    }
    expect(layout.header.right - layout.actions.at(-1)!.box.right, "「更多」没靠右").toBeLessThanOrEqual(1)
    // #2018 B3:定制中心详情头改成两行,自动化详情的计划 / 执行位置 / 项目仍是标题下一行横排。
    expect(layout.sub.length).toBe(3)
    expect(new Set(layout.sub.map((item) => Math.round(item.top))).size, "自动化页头的状态条被拆成了多行").toBe(1)
    // 三个关键数字横排一行(没有数据的「本月花费」不占格)。
    expect(layout.kv.map((cell) => cell.label)).toEqual(["下次运行", "已结束成功", "成功平均用时"])
    expect(new Set(layout.kv.map((cell) => Math.round(cell.box.top))).size, "关键数字没排在一行").toBe(1)
    expect(layout.heads).toEqual(["开始时间", "状态", "用时", "结果", "操作"])
    expect(layout.cells[3]!.text).toBe("找到 3 处未处理的 TODO，已列成清单")
    for (const cell of layout.cells.slice(0, 3)) expect(cell.clipped, `「${cell.text}」读不全`).toBe(false)
    expect(layout.cells[4]!.text).toBe("查看结果")
    expect(layout.cells[4]!.clipped, "「查看结果」读不全").toBe(false)

    await detail.locator("[data-automation-run-now='a1']").click()
    await page.waitForFunction(() => (window as unknown as { __runNowCalls?: string[] }).__runNowCalls?.length === 1)
    expect(await page.evaluate(() => (window as unknown as { __runNowCalls?: string[] }).__runNowCalls)).toEqual(["a1"])
  } finally {
    await page.close()
  }
}, 120_000)

test("#shell-automations 新建表单:模板一行、「时间」两个选择框并排、接下来三次运行一行、取消 / 创建在右下", async () => {
  const page = await browser.newPage({ viewport: { width: 1280, height: 800 }, locale: "zh-CN" })
  try {
    await openScene(page, "automations-sidebar")
    await page.locator("aside[aria-label='自动化'] button[aria-label='新建自动化']").click()
    await page.getByRole("button", { name: "每日站会摘要" }).click()
    const form = page.locator(".cp-auto-page .page-in")
    await form.locator(".cp-auto-upcoming .ui-badge").nth(2).waitFor()
    const layout = await form.evaluate((root) => {
      const box = (el: Element | null) => {
        const r = el!.getBoundingClientRect()
        return { left: r.left, right: r.right, top: r.top, bottom: r.bottom, width: r.width, height: r.height }
      }
      const clipped = (el: Element) => (el as HTMLElement).scrollWidth > (el as HTMLElement).clientWidth + 0.5
      const timeRow = [...root.querySelectorAll(".sr-row")].find((row) => row.querySelector(".t")?.textContent === "时间")!
      return {
        page: box(root),
        chips: [...root.querySelectorAll(".cp-auto-templates .ui-filter-chip")].map((chip) => box(chip)),
        selects: [...timeRow.querySelectorAll(".ui-select")].map((select) => ({ text: (select.textContent ?? "").trim(), box: box(select), clipped: clipped(select.querySelector(".grow")!) })),
        row: box(timeRow),
        badges: [...root.querySelectorAll(".cp-auto-upcoming .ui-badge")].map((badge) => box(badge)),
        buttons: [...root.querySelectorAll(".cp-auto-actions button")].map((button) => ({ text: (button.textContent ?? "").trim(), box: box(button) })),
      }
    })
    expect(new Set(layout.chips.map((chip) => Math.round(chip.top))).size, "模板没排在一行").toBe(1)
    expect(layout.selects.map((select) => select.text)).toEqual(["每个工作日", "09:00"])
    for (const select of layout.selects) {
      expect(select.clipped, `「${select.text}」读不全`).toBe(false)
      expect(select.box.right, "选择框出了行框").toBeLessThanOrEqual(layout.row.right)
    }
    expect(Math.abs(middle(layout.selects[0]!.box) - middle(layout.selects[1]!.box)), "两个选择框不在同一行").toBeLessThanOrEqual(1)
    expect(new Set(layout.badges.map((badge) => Math.round(badge.top))).size, "接下来三次运行没排在一行").toBe(1)
    expect(layout.buttons.map((button) => button.text)).toEqual(["取消", "创建"])
    expect(layout.page.right - layout.buttons[1]!.box.right, "「创建」没靠右").toBeLessThanOrEqual(1)
    expect(layout.buttons[0]!.box.right, "「取消」不在「创建」左边").toBeLessThan(layout.buttons[1]!.box.left)
  } finally {
    await page.close()
  }
}, 120_000)

// SPEC-desktop-execution-feedback AC-03:窄窗、三栏、大字号(窗口缩放 = CSS 视口按比例缩小)下,每一行的开始时间、状态与
// 「查看结果」都完整可见,运行表不横向滚动;很长的摘要只占一行,那一行的「查看结果」点得开结果抽屉。
for (const layoutCase of [
  { name: "三栏", width: 1280, scale: 1 },
  { name: "窄窗", width: 760, scale: 1 },
  { name: "大字号", width: Math.round(1280 / 1.5), scale: 1.5 },
]) {
  test(`AC-03 运行记录(${layoutCase.name}):时间 / 状态 /「查看结果」可见、不横滚;长摘要行打得开结果`, async () => {
    const page = await browser.newPage({ viewport: { width: layoutCase.width, height: 800 }, deviceScaleFactor: layoutCase.scale, locale: "zh-CN" })
    try {
      await openScene(page, "automations-sidebar")
      const detail = page.locator("[data-automation-detail='a1']")
      await detail.locator("tbody tr").nth(3).waitFor()
      const layout = await detail.evaluate((root) => {
        const scroll = root.querySelector<HTMLElement>(".ui-table-scroll") ?? root.querySelector<HTMLElement>(".ui-table")!.parentElement!
        const table = scroll.getBoundingClientRect()
        const visible = (el: Element | null) => {
          if (!el) return false
          const r = el.getBoundingClientRect()
          const shown = getComputedStyle(el).display !== "none" && r.width > 0 && r.height > 0
          return shown && r.left >= table.left - 0.5 && r.right <= table.right + 0.5 && (el as HTMLElement).scrollWidth <= (el as HTMLElement).clientWidth + 0.5
        }
        return {
          overflow: scroll.scrollWidth - scroll.clientWidth,
          rows: [...root.querySelectorAll("tbody tr")].map((row) => {
            const cells = row.querySelectorAll("td")
            const view = [...row.querySelectorAll("button")].find((button) => (button.textContent ?? "").trim() === "查看结果") ?? null
            const height = row.getBoundingClientRect().height
            return { time: visible(cells[0]!), status: visible(cells[1]!), view: visible(view), height }
          }),
        }
      })
      expect(layout.overflow, "运行表出现了横向滚动").toBeLessThanOrEqual(0)
      for (const [index, row] of layout.rows.entries()) {
        expect(row.time, `第 ${index + 1} 行开始时间不全`).toBe(true)
        expect(row.status, `第 ${index + 1} 行状态不全`).toBe(true)
        expect(row.view, `第 ${index + 1} 行「查看结果」不全`).toBe(true)
      }
      // 长摘要行与短摘要行一样高(摘要省略成一行)。
      expect(Math.abs(layout.rows[3]!.height - layout.rows[0]!.height), "长摘要把行撑高了").toBeLessThanOrEqual(1)
      await detail.locator("tbody tr").nth(3).getByRole("button", { name: "查看结果" }).click()
      const sheet = page.locator("[data-automation-run-sheet]")
      await sheet.waitFor()
      expect(await sheet.textContent()).toContain("按负责人和截止日期分组")
    } finally {
      await page.close()
    }
  }, 60_000)
}

// SPEC-desktop-execution-feedback AC-03 / AC-04:约 960px 宽的窗口放大到 160%(CSS 视口 600px)、左栏开着。每一行的
// 「查看结果」与「更多操作」都完整显示、真点得到(不被别的东西盖住);计数按已结束 / 待确认 / 已跳过分开写;
// 「查看全部」列出全部 13 次;待确认那一次「重新查看」后,原行变成已完成、计数跟着变。
test("AC-03 / AC-04 窄窗大字号(960px 窗口、160%、左栏打开):行内动作点得到;计数分开写;查看全部、重新查看后原行与计数更新", async () => {
  const page = await browser.newPage({ viewport: { width: Math.round(960 / 1.6), height: 800 }, deviceScaleFactor: 1.6, locale: "zh-CN" })
  try {
    await page.goto(`${base}pages.html?scene=automations-sidebar&runs=mixed`, { waitUntil: "networkidle" })
    await page.waitForFunction(() => (window as unknown as { __harnessReady?: boolean }).__harnessReady === true)
    expect(await page.locator("aside.cs[aria-label='自动化']").isVisible(), "左栏没开着").toBe(true)
    const detail = page.locator("[data-automation-detail='a1']")
    await detail.locator("tbody tr").nth(9).waitFor()
    const measure = () =>
      detail.evaluate((root) => {
        const scroll = root.querySelector<HTMLElement>(".ui-table-scroll") ?? root.querySelector<HTMLElement>(".ui-table")!.parentElement!
        const reachable = (el: Element | null) => {
          if (!el) return "missing"
          el.scrollIntoView({ block: "center" })
          const r = el.getBoundingClientRect()
          const table = scroll.getBoundingClientRect()
          const cell = el.closest("td")!.getBoundingClientRect()
          if (r.width <= 0 || r.height <= 0) return "hidden"
          if (r.left < table.left - 0.5 || r.right > table.right + 0.5) return "outside"
          // 挤出了自己的单元格(压到左边的状态列上)也算放不下。
          if (r.left < cell.left - 0.5 || r.right > cell.right + 0.5 || r.top < cell.top - 0.5 || r.bottom > cell.bottom + 0.5) return "overflows-cell"
          if ((el as HTMLElement).scrollWidth > (el as HTMLElement).clientWidth + 0.5) return "clipped"
          const top = document.elementFromPoint((r.left + r.right) / 2, (r.top + r.bottom) / 2)
          return top && (top === el || el.contains(top)) ? "ok" : "covered"
        }
        return {
          overflow: scroll.scrollWidth - scroll.clientWidth,
          rows: [...root.querySelectorAll("tbody tr")].map((row) => {
            const view = [...row.querySelectorAll("button")].find((button) => (button.textContent ?? "").trim() === "查看结果") ?? null
            const cells = row.querySelectorAll("td")
            const whole = (cell: HTMLElement) => cell.getBoundingClientRect().width > 0 && cell.scrollWidth <= cell.clientWidth + 0.5
            return {
              time: whole(cells[0]!),
              status: whole(cells[1]!),
              view: reachable(view),
              more: reachable(row.querySelector("[aria-label^='更多操作']")),
            }
          }),
        }
      })
    const counts = detail.locator("[data-automation-counts]")
    const layout = await measure()
    expect(layout.overflow, "运行表出现了横向滚动").toBeLessThanOrEqual(0)
    expect(layout.rows).toHaveLength(10)
    for (const [index, row] of layout.rows.entries()) {
      expect(row.time, `第 ${index + 1} 行开始时间不全`).toBe(true)
      expect(row.status, `第 ${index + 1} 行状态不全`).toBe(true)
      expect(row.view, `第 ${index + 1} 行「查看结果」`).toBe("ok")
      expect(row.more, `第 ${index + 1} 行「更多操作」`).toBe("ok")
    }
    expect((await counts.textContent())?.trim()).toBe("已结束 11 次，待确认 1 次，已跳过 1 次（列出最近 10 次）")

    // 「查看全部」:窄窗大字号下照样点得到,列出全部 13 次。
    await detail.getByRole("button", { name: "查看全部" }).click()
    await detail.locator("tbody tr").nth(12).waitFor()
    expect(await detail.locator("tbody tr").count()).toBe(13)
    expect((await counts.textContent())?.trim()).toBe("已结束 11 次，待确认 1 次，已跳过 1 次")
    expect((await measure()).rows.every((row) => row.view === "ok" && row.more === "ok"), "查看全部后有一行的动作点不到").toBe(true)

    // 待确认那一次:真点「查看结果」打开抽屉,「重新查看」后原行与计数更新(没有新增一次运行)。
    const pending = detail.locator("tbody tr").nth(1)
    expect((await pending.locator("td").nth(1).textContent())?.trim()).toBe("待确认")
    await pending.getByRole("button", { name: "查看结果" }).click()
    const sheet = page.locator("[data-automation-run-sheet]")
    await sheet.waitFor()
    await sheet.getByRole("button", { name: "重新查看" }).click()
    await sheet.getByText("已重新查看原运行：已完成").waitFor()
    await page.waitForFunction(() => document.querySelector("[data-automation-counts]")?.textContent?.trim() === "已结束 12 次，已跳过 1 次")
    expect((await pending.locator("td").nth(1).textContent())?.trim()).toBe("已完成")
    expect(await detail.locator("tbody tr").count()).toBe(13)
  } finally {
    await page.close()
  }
}, 90_000)

// SPEC-desktop-execution-feedback AC-09:写错的时刻就地标出、时刻框留空,不折成 09:00;选好后保存的计划就是画面上那一个。
test("AC-09 新建表单:「每天 25:61」标出无效片段、时刻待选;选 10:30 后保存的是每天 10:30", async () => {
  const page = await browser.newPage({ viewport: { width: 1280, height: 800 }, locale: "zh-CN" })
  try {
    await openScene(page, "automations-sidebar")
    await page.locator("aside[aria-label='自动化'] button[aria-label='新建自动化']").click()
    const form = page.locator(".cp-auto-page .page-in")
    await form.locator("textarea").fill("每天 25:61，汇总当天待处理事项")
    await form.getByText("未识别的时刻「25:61」").waitFor()
    const timeRow = form.locator(".sr-row").filter({ has: page.locator(".t", { hasText: /^时间$/ }) })
    const selects = timeRow.locator(".ui-select")
    expect((await selects.nth(0).textContent())?.trim()).toBe("每天")
    expect((await selects.nth(1).textContent())?.trim()).toBe("请选择时刻")
    // 时刻没选之前不推算「接下来三次运行」(没有一个 09:00 被当成计划)。
    expect(await form.locator(".cp-auto-upcoming").count()).toBe(0)
    const create = form.locator(".cp-auto-actions button", { hasText: "创建" })
    expect(await create.isEnabled(), "时刻没选就能创建").toBe(false)

    await selects.nth(1).click()
    await page.getByRole("option", { name: "10:30" }).click()
    await form.getByText("已识别为").waitFor()
    const shown = (await form.locator(".sr-row .ui-select").allTextContents()).map((value) => value.trim())
    expect(shown).toContain("10:30")
    await create.click()
    await page.waitForFunction(() => ((window as unknown as { __saveCalls?: unknown[] }).__saveCalls ?? []).length === 1)
    const saved = await page.evaluate(() => (window as unknown as { __saveCalls: Array<{ schedule: unknown; prompt: string }> }).__saveCalls[0]!)
    expect(saved.schedule).toEqual({ kind: "cron", expr: "30 10 * * *" })
    expect(saved.prompt).not.toContain("25:61")
  } finally {
    await page.close()
  }
}, 120_000)

// AC-09 多日的自定义周期:越界时刻同样就地标出、「几点」留空;日子照原句(周一和周四)保留,不被换成每天;选好时刻后
// 预览与保存的都是「周一/四 + 选的时刻」。
test("AC-09 新建表单:「每周一和周四 25:61」保留周一/四、时刻待选;选 10:30 后预览与保存一致", async () => {
  const page = await browser.newPage({ viewport: { width: 1280, height: 800 }, locale: "zh-CN" })
  try {
    await openScene(page, "automations-sidebar")
    await page.locator("aside[aria-label='自动化'] button[aria-label='新建自动化']").click()
    const form = page.locator(".cp-auto-page .page-in")
    await form.locator("textarea").fill("每周一和周四 25:61，备份")
    await form.getByText("未识别的时刻「25:61」").waitFor()
    const timeRow = form.locator(".sr-row").filter({ has: page.locator(".t", { hasText: /^时间$/ }) })
    const selects = timeRow.locator(".ui-select")
    expect((await selects.nth(0).textContent())?.trim()).toBe("每周一/四")
    expect((await selects.nth(1).textContent())?.trim()).toBe("请选择时刻")
    expect(await form.locator(".cp-auto-upcoming").count()).toBe(0)
    const create = form.locator(".cp-auto-actions button", { hasText: "创建" })
    expect(await create.isEnabled(), "时刻没选就能创建").toBe(false)

    await selects.nth(1).click()
    await page.getByRole("option", { name: "10:30" }).click()
    await form.getByText("已识别为").waitFor()
    expect(await form.textContent()).toContain("每周一/四 10:30")
    expect((await selects.nth(0).textContent())?.trim()).toBe("每周一/四")
    await create.click()
    await page.waitForFunction(() => ((window as unknown as { __saveCalls?: unknown[] }).__saveCalls ?? []).length === 1)
    const saved = await page.evaluate(() => (window as unknown as { __saveCalls: Array<{ schedule: unknown; prompt: string }> }).__saveCalls[0]!)
    expect(saved.schedule).toEqual({ kind: "cron", expr: "30 10 * * 1,4" })
    expect(saved.prompt).not.toContain("25:61")
  } finally {
    await page.close()
  }
}, 120_000)

// #shell-automations 左栏在真浏览器里的版式:任务行是两行(状态点在名字左边、第二行完整可读),云端任务行尾的云在
// 行内靠右,运行位置筛选三段都读得全,底部「登录时启动」贴着左栏底边、开关靠右;「全部暂停」在标题旁(样张底部没有它)。
test("#shell-automations 左栏:两行任务行、筛选读得全、底部开关靠右、全部暂停在标题旁", async () => {
  const page = await browser.newPage({ viewport: { width: 1280, height: 800 }, locale: "zh-CN" })
  try {
    await openScene(page, "automations-sidebar")
    const side = page.locator("aside.cs[aria-label='自动化']")
    await side.locator(".cs-body .cs-item").nth(4).waitFor()
    const layout = await side.evaluate((aside) => {
      const box = (el: Element | null) => {
        const r = el!.getBoundingClientRect()
        return { left: r.left, right: r.right, top: r.top, bottom: r.bottom, height: r.height }
      }
      const clipped = (el: Element | null) => (el as HTMLElement).scrollWidth > (el as HTMLElement).clientWidth + 0.5
      const rows = [...aside.querySelectorAll(".cs-body .cs-item")].map((row) => ({
        name: row.querySelector(".stack .lbl")!.textContent,
        when: row.querySelector(".stack small")!.textContent,
        row: box(row),
        dot: box(row.querySelector(".ui-status .d")),
        label: box(row.querySelector(".stack .lbl")),
        small: box(row.querySelector(".stack small")),
        whenClipped: clipped(row.querySelector(".stack small")),
        cloud: row.querySelector(".meta [aria-label='云端']") ? box(row.querySelector(".meta")) : null,
      }))
      const segments = [...aside.querySelectorAll(".cs-filter .ui-seg-item")].map((item) => ({ text: item.textContent, clipped: clipped(item) }))
      const switches = [...aside.querySelectorAll(".cs-foot .cs-switch-row")].map((row) => ({
        label: row.querySelector(".lbl")!.textContent,
        row: box(row),
        control: box(row.querySelector(".ui-switch")),
        labelBox: box(row.querySelector(".lbl")),
      }))
      return {
        aside: box(aside),
        foot: box(aside.querySelector(".cs-foot")),
        plus: box(aside.querySelector(".cs-h button[aria-label='新建自动化']")),
        pause: box(aside.querySelector(".cs-h button[aria-label='全部暂停']")),
        rows,
        segments,
        switches,
      }
    })

    expect(layout.rows.map((row) => row.name)).toContain("依赖安全巡检")
    for (const row of layout.rows) {
      expect(row.row.height, `${row.name}:不是两行行高`).toBeGreaterThanOrEqual(40)
      expect(row.dot.right, `${row.name}:状态点不在名字左边`).toBeLessThanOrEqual(row.label.left)
      expect(row.small.top, `${row.name}:第二行没在名字下面`).toBeGreaterThanOrEqual(row.label.bottom - 1)
      expect(row.whenClipped, `${row.name}:第二行「${row.when}」读不全`).toBe(false)
      expect(row.small.bottom, `${row.name}:第二行出了行框`).toBeLessThanOrEqual(row.row.bottom)
    }
    expect(layout.rows.find((row) => row.name === "依赖安全巡检")!.when).toMatch(/^运行中 · 02:1\d$/)
    expect(layout.rows.find((row) => row.name === "清理过期的预览分支")!.when).toBe("已暂停")
    const cloud = layout.rows.find((row) => row.cloud)!
    expect(cloud.name).toBe("每周汇总线上报错并分组成一份很长很长的报告")
    expect(cloud.cloud!.right, "云图标出了行框").toBeLessThanOrEqual(cloud.row.right)
    expect(cloud.cloud!.left, "长名字把云挤到了名字上").toBeGreaterThanOrEqual(cloud.label.right)

    expect(layout.segments.map((item) => item.text)).toEqual(["全部5", "本机4", "云端1"])
    expect(layout.segments.every((item) => !item.clipped), "筛选文字读不全").toBe(true)

    expect(layout.plus.right).toBeLessThanOrEqual(layout.aside.right)
    expect(layout.pause.right, "「全部暂停」不在「+」左边").toBeLessThanOrEqual(layout.plus.left)
    expect(Math.abs(middle(layout.pause) - middle(layout.plus)), "「全部暂停」与「+」不在同一行").toBeLessThanOrEqual(1)
    expect(layout.foot.bottom, "开关没贴着左栏底边").toBeCloseTo(layout.aside.bottom, 0)
    expect(layout.switches.map((row) => row.label)).toEqual(["登录时启动 Code Puppy"])
    for (const row of layout.switches) {
      expect(row.control.right, `${row.label}:开关出了行框`).toBeLessThanOrEqual(row.row.right)
      expect(row.row.right - row.control.right, `${row.label}:开关没靠右`).toBeLessThanOrEqual(12)
      expect(row.control.left, `${row.label}:开关压在文字上`).toBeGreaterThanOrEqual(row.labelBox.right)
      expect(Math.abs((row.control.top + row.control.bottom) / 2 - (row.labelBox.top + row.labelBox.bottom) / 2), `${row.label}:文字与开关不在一条线上`).toBeLessThanOrEqual(2)
    }
  } finally {
    await page.close()
  }
}, 120_000)
