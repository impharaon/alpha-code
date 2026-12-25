// 正式版一整个窗口的一张画面:生产入口 `src/renderer/index.html` 在隔离的无头 Chromium 里跑,窗口之外的一切由
// world.ts 顶替。不碰装好的应用、它的数据、钥匙串或网络。
// 运行:`bun test-visual/released/shot.ts <page> <light|dark> <out.png>`(在 packages/ui-mac 下;平时经
// `bun scripts/native-pages/shot.ts released …`)。旁边的 `.txt` 是画出来的每个控件与每段
// 文字的尺寸与样式。`RELEASED_SHOT_DEBUG=1` 列出页面要而 world.ts 没有的数据。
import { mkdirSync } from "node:fs"
import { tmpdir } from "node:os"
import { dirname, resolve } from "node:path"
import { fileURLToPath } from "node:url"
import type { Page } from "playwright-core"
import { createServer } from "vite"
import { rendererPlugins } from "../../scripts/renderer-vite"
import { launch } from "./browser"

const here = fileURLToPath(new URL(".", import.meta.url))
const [page, look, out, ...rest] = process.argv.slice(2)

const button = (name: string) => (view: Page) => view.getByRole("button", { name, exact: true }).first().click()
const openChat = async (view: Page) => {
  await view.getByText("看看周报文件夹", { exact: true }).first().click()
  // 焦点留在列表的那一行上,画出来的会是它的悬停态。
  await view.evaluate(() => (document.activeElement as HTMLElement | null)?.blur())
}
const write = async (view: Page) => {
  await openChat(view)
  await view.locator("textarea").first().fill("把三件事改成一段话，语气平实一点，\n最后补一句下周要做什么。")
}
/** 设置里的一节。 */
const section = (name: string) => async (view: Page) => {
  await button("设置")(view)
  await view.getByRole("button", { name, exact: true }).first().click()
}

/** 定制中心的一个频道,再点 `then` 里的一张卡。 */
const hub = (channel: string, then?: string) => async (view: Page) => {
  await button("定制中心")(view)
  await button(channel)(view)
  if (then) await view.locator("main, [role=region]").getByText(then, { exact: true }).first().click()
}
/** 内置能力 `name` 的「⋯」,再点 `then` 里的一项。 */
const builtin = (channel: string, name: string, then?: string) => async (view: Page) => {
  await hub(channel)(view)
  await view.getByRole("button", { name: `系统内置 ${name} 更多` }).click()
  if (then) await view.getByRole("menuitem", { name: then, exact: true }).click()
}
const searchHub = (text: string) => async (view: Page) => {
  await hub("连接器")(view)
  await view.getByPlaceholder("搜索连接器").fill(text)
}

/** 每一页怎么从刚启动的窗口走过去,和到了那里必须都看得见的文字(没全到就还在读取)。 */
const PAGES: Record<string, { go?: (view: Page) => Promise<unknown>; sees: string[] }> = {
  home: { sees: ["我们要处理什么", "整理上周的会议记录", "DeepSeek V4 Flash"] },
  chat: { go: openChat, sees: ["输入法可以组字", "DeepSeek V4 Flash"] },
  composer: { go: write, sees: ["输入法可以组字", "DeepSeek V4 Flash"] },
  "model-picker": { go: (view) => view.getByRole("button", { name: "DeepSeek V4 Flash" }).first().click(), sees: ["DeepSeek V4 Pro"] },
  approval: { go: openChat, sees: ["ls -la", "始终允许"] },
  settings: { go: button("设置"), sees: ["语言"] },
  account: { go: section("账户与用量"), sees: ["账单", "¥1,000.00"] },
  extensions: { go: button("定制中心"), sees: ["搜索连接器"] },
  "ext-reached": { go: hub("连接器"), sees: ["搜索连接器", "云端任务"] },
  "ext-skills": { go: hub("技能"), sees: ["搜索技能", "MCP 服务开发指南"] },
  "ext-agents": { go: hub("助手"), sees: ["搜索助手"] },
  "ext-packages": { go: hub("扩展包"), sees: ["搜索扩展包", "开发工具包"] },
  "ext-search": { go: searchHub("git"), sees: ["Git 版本管理"] },
  "ext-no-match": { go: searchHub("没有这样的"), sees: [] },
  "ext-offer": { go: hub("连接器", "音视频理解"), sees: ["音视频理解"] },
  "ext-offer-package": { go: hub("扩展包", "开发工具包"), sees: ["conventional-commits"] },
  "ext-cloud": { go: hub("连接器", "云端代码审查"), sees: ["代码审查"] },
  "ext-installed": { go: hub("连接器"), sees: ["Git 版本管理"] },
  "ext-packages-installed": { go: hub("扩展包"), sees: ["开发工具包"] },
  "ext-skills-installed": { go: hub("技能"), sees: ["conventional-commits"] },
  "ext-agents-installed": { go: hub("助手"), sees: ["code-reviewer"] },
  "ext-menu": { go: async (view) => (await hub("连接器")(view), await view.getByRole("button", { name: /管理.*Git 版本管理|Git 版本管理.*(更多|操作)/ }).first().click()), sees: ["移除"] },
  "ext-package": { go: hub("扩展包", "开发工具包"), sees: ["safe-refactor"] },
  "ext-package-connector": { go: hub("连接器", "GitHub（官方，完整）"), sees: ["部分就绪"] },
  "ext-skill": { go: hub("技能", "conventional-commits"), sees: ["指令说明"] },
  "ext-agent": { go: hub("助手", "code-reviewer"), sees: ["角色设定"] },
  "ext-builtin-menu": { go: builtin("助手", "plan"), sees: ["恢复默认设置"] },
  "ext-builtin-text": { go: builtin("技能", "/init", "自定义"), sees: ["保存并生效"] },
  "ext-builtin-ask": { go: builtin("助手", "build", "禁用"), sees: ["禁用 build？"] },
  "ext-builtin-changed": { go: hub("助手"), sees: ["已隐藏"] },
  automations: { go: button("自动化"), sees: ["每天汇总周报"] },
}

const wanted = PAGES[page ?? ""]
if (!wanted || (look !== "light" && look !== "dark") || !out || rest.length) {
  console.error(`usage: shot.ts <${Object.keys(PAGES).join("|")}> <light|dark> <out.png>`)
  process.exit(2)
}

/** 与正式版窗口的出厂尺寸相同(src/main/windows.ts createMainWindow),原生端截图用同一个。 */
const SIZE = { width: 1280, height: 800 }

// 按发布构建来:开发才有的浮层(MAP)不进画面。
process.env.NODE_ENV = "production"
const world = await Bun.build({ entrypoints: [resolve(here, "world.ts")], target: "browser", format: "iife" })
if (!world.success) throw new AggregateError(world.logs, "world.ts does not build")
const script = `window.__released = ${JSON.stringify({ page, look })};\n${await world.outputs[0]!.text()}`

const server = await createServer({
  configFile: false,
  root: resolve(here, "../../src/renderer"),
  plugins: rendererPlugins("prod"),
  cacheDir: resolve(process.env.RELEASED_SHOT_CACHE ?? resolve(tmpdir(), `codepuppy-released-shot-${Bun.hash(import.meta.dir).toString(36)}`)),
  logLevel: "error",
  server: { host: "127.0.0.1", port: 0, hmr: false, fs: { allow: [resolve(here, "../../../..")] } },
})
await server.listen()
const browser = await launch()
try {
  const context = await browser.newContext({ viewport: SIZE, deviceScaleFactor: 2, locale: "zh-CN", timezoneId: "Asia/Shanghai", colorScheme: look })
  // 产品自己的请求都由 world.ts 接住;漏网的一律不出这台机器。
  await context.route((url) => url.hostname !== "127.0.0.1", (route) => route.abort())
  // 钟停在原生端测试用的同一刻(codepuppy-desktop/tests/support/entrypoints.rs 的 NOW),画面不随运行的日子变。
  await context.clock.setFixedTime(1_797_912_000_000)
  await context.addInitScript({ content: script })
  const view = await context.newPage()
  const errors: string[] = []
  view.on("pageerror", (error) => errors.push(String(error.stack ?? error)))
  view.on("console", (message) => message.type() === "error" && errors.push(message.text()))
  await view.goto(server.resolvedUrls!.local[0]!, { waitUntil: "load" })
  const report = async () => {
    if (!process.env.RELEASED_SHOT_DEBUG) return
    const seen = await view.evaluate(() => ({ missing: [...new Set((window as never as { __missing: string[] }).__missing)], unrouted: [...new Set((window as never as { __unrouted: string[] }).__unrouted)] }))
    console.error(JSON.stringify({ ...seen, errors }, null, 1))
  }
  /** 画出来的每个控件与每段文字:位置与尺寸、角色、字号/字重、文字色、底色、圆角、文字或名字。 */
  const measure = () =>
    view.evaluate(() =>
      [...document.querySelectorAll<HTMLElement>("body *")].flatMap((item) => {
        const said = [...item.childNodes].filter((node) => node.nodeType === Node.TEXT_NODE).map((node) => node.textContent!.trim()).join(" ").trim()
        const box = item.getBoundingClientRect()
        const isControl = item.matches("button,a,input,textarea,select,[role]")
        if ((!said && !isControl) || box.width < 2 || !item.checkVisibility({ checkOpacity: true, checkVisibilityCSS: true })) return []
        const style = getComputedStyle(item)
        const place = [box.x, box.y, box.width, box.height].map((n) => n.toFixed(1)).join(" ")
        return [`${place} | ${item.getAttribute("role") ?? item.tagName.toLowerCase()} | ${style.fontSize}/${style.fontWeight} ${style.color} on ${style.backgroundColor} r${style.borderRadius} | ${said || item.getAttribute("aria-label") || item.getAttribute("placeholder") || ""}`]
      }),
    )
  try {
    await view.locator(".ui-root").first().waitFor({ timeout: 60_000 })
    const drawn = await view.evaluate(() => document.documentElement.dataset.colorScheme)
    if (drawn !== look) throw new Error(`the page is drawn ${drawn}, not ${look}`)
    await wanted.go?.(view)
    for (const text of wanted.sees) await view.getByText(text).or(view.getByPlaceholder(text)).filter({ visible: true }).first().waitFor({ timeout: 15_000 })
    // 指针移到窗口边上:画面不带悬停态。
    await view.mouse.move(SIZE.width / 2, 2)
    await view.waitForTimeout(800)
  } catch (error) {
    await report()
    await view.screenshot({ path: `${out}.failed.png` })
    throw error
  }
  await report()
  mkdirSync(dirname(resolve(out)), { recursive: true })
  await view.screenshot({ path: out })
  await Bun.write(out.replace(/\.png$/, ".txt"), `${(await measure()).join("\n")}\n`)
  console.log(out)
} finally {
  await browser.close()
  await server.close()
}
