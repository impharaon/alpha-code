// 正式版一整个窗口的一张画面:生产入口 `src/renderer/index.html` 在隔离的无头 Chromium 里跑,窗口之外的一切由
// world.ts 顶替。不碰装好的应用、它的数据、钥匙串或网络。
// 运行:`bun test-visual/released/shot.ts <page> <light|dark> <out.png>`(在 packages/ui-mac 下;平时经
// `bun scripts/native-pages/shot.ts released …`)。旁边的 `.txt` 是画出来的每个控件与每段
// 文字的尺寸与样式。`RELEASED_SHOT_DEBUG=1` 列出页面要而 world.ts 没有的数据;`SHOT_WIDTH`、`SHOT_FONT` 见 native-pages/shot.ts。
import { mkdirSync } from "node:fs"
import { tmpdir } from "node:os"
import { dirname, resolve } from "node:path"
import { fileURLToPath } from "node:url"
import type { Page } from "playwright-core"
import { createServer } from "vite"
import { rendererPlugins } from "../../scripts/renderer-vite"
import { launch } from "./browser"
import { NARROW } from "./chat"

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
/** 对话开着,输入框里是 `words`。 */
const type = (words: string) => async (view: Page) => {
  await openChat(view)
  await view.locator("textarea").first().click()
  await view.keyboard.type(words)
}
/** 做过的步骤摊开,第一步也点开。 */
const unfold = async (view: Page) => {
  await openChat(view)
  await view.locator(".a-tl-pf-sum").first().click()
  await view.locator(".a-tl-pf-step").first().click()
}
/** 对话开着,右栏停在 `tab` 上。 */
const rail = (tab: string, then?: (view: Page) => Promise<unknown>) => async (view: Page) => {
  await openChat(view)
  await view.getByRole("button", { name: "展开右栏", exact: true }).click()
  await view.getByRole("tab", { name: tab }).first().click()
  await then?.(view)
  await view.evaluate(() => (document.activeElement as HTMLElement | null)?.blur())
}
/** 审查里打开 summary.ts,给一行写好评论,再给另一行打开输入框。 */
const comment = rail("审查", async (view) => {
  await view.getByRole("tabpanel").getByRole("button", { name: "summary.ts" }).first().click()
  const write = async (line: string, note: string) => {
    const at = view.locator(".a-rvw-dl", { hasText: line }).first()
    await at.hover()
    await at.getByRole("button", { name: "添加评论" }).click()
    await view.locator(".a-rvw-cmtedit textarea").fill(note)
  }
  await write("summary(names = FILES)", "为什么要留一个默认值？")
  await view.locator(".a-rvw-cmtedit").getByRole("button", { name: "评论", exact: true }).click()
  await write("const said", "换个名字，叫 things")
})
/** 工作区文件列表里的一行。 */
const row = (name: string) => (view: Page) => view.getByRole("treeitem", { name }).first().click()
/** 设置里的一节。 */
const section = (name: string) => async (view: Page) => {
  await button("设置")(view)
  await view.getByRole("button", { name, exact: true }).first().click()
}

/** 设置里的一节,从开着的对话过去:这一节说的是那个文件夹。 */
const ofTheFolder = (go: (view: Page) => Promise<unknown>) => async (view: Page) => {
  await openChat(view)
  await go(view)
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

/** 自动化里那条任务的一个标签页。 */
const taskTab = (name: string) => async (view: Page) => {
  await button("自动化")(view)
  await view.getByRole("tab", { name, exact: true }).click()
  await view.evaluate(() => (document.activeElement as HTMLElement | null)?.blur())
}

/** 有未恢复问题时的「诊断与恢复」,顶栏的「问题 N」展开着。 */
const problems = async (view: Page) => {
  await section("诊断与恢复")(view)
  await view.getByRole("button", { name: "1 个未恢复问题" }).click()
}

/** 设置里的一节,滚到最下面。 */
const toTheEnd = (name: string) => async (view: Page) => {
  await section(name)(view)
  await view.getByRole("row").last().scrollIntoViewIfNeeded({ timeout: 15_000 })
  await view.mouse.move(800, 500)
  await view.mouse.wheel(0, 4000)
}

/** 「模型与服务商」,再依次按下这些按钮。 */
const models = (...names: string[]) => async (view: Page) => {
  await section("模型与服务商")(view)
  for (const name of names) await button(name)(view)
}
const addsOwn = async (view: Page) => {
  await models("添加服务商")(view)
  await view.getByRole("alertdialog").locator("button").filter({ hasText: "DeepSeek" }).click()
  await view.getByRole("option").last().click()
}
const typesKey = async (view: Page) => {
  await models("DeepSeek 更多操作")(view)
  await view.getByRole("menuitem").first().click()
  await view.getByRole("alertdialog").locator("input").first().fill("sk-first-0001")
  await view.getByRole("alertdialog").getByRole("button", { name: "测试", exact: true }).click()
}

/** 左栏里那段对话的菜单,和菜单里的一项。 */
const chatMenu = async (view: Page) => {
  await openChat(view)
  await view.locator(".cs-item", { hasText: "看看周报文件夹" }).first().hover()
  await view.getByRole("button", { name: "对话操作" }).first().click()
}
const inChatMenu = (name: string) => async (view: Page) => {
  await chatMenu(view)
  await view.getByRole("menuitem", { name }).click()
}

/** ⌘K 打开的搜索,输入框里是 `words`。 */
const search = (words: string) => async (view: Page) => {
  await openChat(view)
  await view.keyboard.press("Meta+k")
  await view.getByPlaceholder("搜索对话、文件、扩展、设置与操作").fill(words)
}

/** 每一页怎么从刚启动的窗口走过去,和到了那里必须都看得见的文字(没全到就还在读取)。 */
const PAGES: Record<string, { go?: (view: Page) => Promise<unknown>; sees: string[] }> = {
  home: { sees: ["我们要处理什么", "整理上周的会议记录", "DeepSeek V4 Flash"] },
  chat: { go: openChat, sees: ["输入法可以组字", "DeepSeek V4 Flash"] },
  composer: { go: write, sees: ["输入法可以组字", "DeepSeek V4 Flash"] },
  "model-picker": { go: (view) => view.getByRole("button", { name: "DeepSeek V4 Flash" }).first().click(), sees: ["DeepSeek V4 Pro"] },
  approval: { go: openChat, sees: ["ls -la", "始终允许"] },
  "chat-working": { go: openChat, sees: ["数一数周报有几个字"] },
  "chat-answering": { go: openChat, sees: ["原声窗口"] },
  "chat-steps": { go: unfold, sees: ["要我补上吗", "weekly.md"] },
  "chat-error": { go: openChat, sees: ["把周报里的错字改掉"] },
  "chat-queue": { go: openChat, sees: ["改完给我看看全文"] },
  "chat-question": { go: openChat, sees: ["部门负责人"] },
  "chat-long": { go: async (view) => (await openChat(view), await view.getByText("第 12 件事先写结果").waitFor(), await view.mouse.move(780, 300), await view.mouse.wheel(0, -900)), sees: ["到底部"] },
  "chat-narrow": { go: openChat, sees: ["要我补上吗"] },
  "composer-tiers": { go: async (view) => (await openChat(view), await view.locator(".a-chip-perm").click()), sees: ["请求审批"] },
  "composer-add": { go: async (view) => (await openChat(view), await button("添加附件、计划模式或助手")(view)), sees: ["计划模式"] },
  "composer-commands": { go: type("/"), sees: ["审查代码改动", "keep working"] },
  "composer-files": { go: type("@"), sees: ["notes.txt"] },
  settings: { go: button("设置"), sees: ["语言"] },
  "settings-tools": { go: ofTheFolder(section("工具与网络")), sees: ["运行命令", "weekly-report"] },
  "settings-sites": { go: ofTheFolder(toTheEnd("工具与网络")), sees: ["git status", "pypi.org:443"] },
  "settings-appearance": { go: section("外观"), sees: ["浅色与深色"] },
  "settings-notifications": { go: section("通知"), sees: ["系统通知"] },
  "settings-keybinds": { go: section("快捷键"), sees: ["全部恢复默认"] },
  "settings-memory": { go: section("存储与记忆"), sees: ["记忆"] },
  "settings-runtimes": { go: section("运行环境"), sees: ["WSL", "内核"] },
  "settings-diagnostics": { go: section("诊断与恢复"), sees: ["未恢复问题"] },
  "settings-problems": { go: problems, sees: ["平台模型清单暂时取不到", "问题 1"] },
  account: { go: section("账户与用量"), sees: ["账单", "¥1,000.00"] },
  "account-signed-out": { go: section("账户与用量"), sees: ["登录后可以查看账户与用量"] },
  "account-used-up": { go: section("账户与用量"), sees: ["账单", "17:00"] },
  "account-bills": { go: toTheEnd("账户与用量"), sees: ["12-16 11:49"] },
  "account-loading": { go: section("账户与用量"), sees: ["最近 7 日花费"] },
  "account-failed": { go: section("账户与用量"), sees: ["最近 7 日花费", "重试"] },
  "account-menu": { go: button("账户与偏好"), sees: ["退出登录", "今日用量"] },
  models: { go: models(), sees: ["还没有接入自己的服务商", "DeepSeek V4 Pro"] },
  "models-keys": { go: models("测试"), sees: ["可用 · 12 毫秒", "llm.example.com"] },
  "models-refused": { go: models("测试"), sees: ["连不上", "密钥需要重新输入"] },
  "models-more": { go: models("公司内网网关 更多操作"), sees: ["移除"] },
  "models-add": { go: models("添加服务商"), sees: ["粘贴服务商给你的密钥"] },
  "models-service": { go: addsOwn, sees: ["接口类型", "多个用逗号隔开"] },
  "models-key": { go: typesKey, sees: ["DeepSeek 密钥", "连通,12 毫秒"] },
  "models-failed": { go: models(), sees: ["暂时拿不到平台价格"] },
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
  "automations-new": {
    go: async (view) => {
      await button("自动化")(view)
      await button("新建自动化")(view)
      await view.getByLabel("要定时做的事").fill("每天 9 点汇总周报")
    },
    sees: ["已识别为", "接下来"],
  },
  "automations-content": { go: taskTab("任务内容"), sees: ["要做的事"] },
  "automations-settings": { go: taskTab("设置"), sees: ["完成后通知我"] },
  "chat-menu": { go: chatMenu, sees: ["复制对话内容"] },
  rename: { go: inChatMenu("重命名"), sees: ["重命名对话"] },
  delete: { go: inChatMenu("删除"), sees: ["删除这个对话?"] },
  search: { go: search(""), sees: ["快捷操作"] },
  "search-found": { go: search("notes"), sees: ["项目文件"] },
  gone: { go: (view) => view.getByText("把周报改成三段", { exact: true }).first().click(), sees: ["这个对话已不存在", "新建对话"] },
  zoomed: { go: openChat, sees: ["输入法可以组字", "DeepSeek V4 Flash"] },
  files: { go: rail("文件"), sees: ["notes.txt", "本次产出"] },
  changes: { go: rail("审查", (view) => view.getByRole("tabpanel").getByRole("button", { name: "summary.ts" }).first().click()), sees: ["linesOf"] },
  comments: { go: comment, sees: ["summary.ts:14 ·"] },
  block: { go: async (view) => (await openChat(view), await button("在预览中打开")(view), await view.getByRole("tab", { name: "数据表" }).waitFor()), sees: ["右栏照正式版改"] },
  terminal: { go: rail("终端", (view) => view.getByRole("button", { name: "新建终端" }).first().click()), sees: ["运行中"] },
  preview: { go: rail("文件", row("周报.md")), sees: ["写验收记录"] },
  code: { go: rail("文件", async (view) => (await row("src")(view), await row("summary.ts")(view))), sees: ["readFileSync"] },
}

/** 钱包有自己的窗口(src/main/wallet-window.ts),扣掉标题栏是这么大。网页到来之前和没有来的时候,它都是空的白窗。 */
const WALLET = { width: 440, height: 728 }
const BLANK = ["wallet-loading", "wallet-failed"]

const wanted = PAGES[page ?? ""] ?? (BLANK.includes(page ?? "") ? { sees: [] } : undefined)
if (!wanted || (look !== "light" && look !== "dark") || !out || rest.length) {
  console.error(`usage: shot.ts <${[...Object.keys(PAGES), ...BLANK].join("|")}> <light|dark> <out.png>`)
  process.exit(2)
}

/** 与正式版窗口的出厂尺寸相同(src/main/windows.ts createMainWindow),原生端截图用同一个。 */
const SIZE = { width: page === "chat-narrow" ? NARROW : Number(process.env.SHOT_WIDTH ?? 1280), height: 800 }
/** 放大一档就是主进程的 setZoomFactor(1.2):窗口里的点数变少、像素变密,图片大小不变。 */
const ZOOM = page === "zoomed" ? 1.2 : 1
const VIEWPORT = { width: Math.round(SIZE.width / ZOOM), height: Math.round(SIZE.height / ZOOM) }

if (BLANK.includes(page!)) {
  const browser = await launch()
  const view = await browser.newPage({ viewport: WALLET, deviceScaleFactor: 2, colorScheme: look })
  // 画的是窗口的 `backgroundColor`,明暗两种外观都是白的;浏览器自己的空白页随外观变黑。
  await view.goto("data:text/html,<!doctype html>")
  mkdirSync(dirname(resolve(out)), { recursive: true })
  await view.screenshot({ path: out })
  await Bun.write(out.replace(/\.png$/, ".txt"), "")
  await browser.close()
  console.log(out)
  process.exit(0)
}

// 按发布构建来:开发才有的浮层(MAP)不进画面。
process.env.NODE_ENV = "production"
const world = await Bun.build({ entrypoints: [resolve(here, "world.ts")], target: "browser", format: "iife" })
if (!world.success) throw new AggregateError(world.logs, "world.ts does not build")
const script = `window.__released = ${JSON.stringify({ page, look, font: Number(process.env.SHOT_FONT ?? 14) })};\n${await world.outputs[0]!.text()}`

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
  const context = await browser.newContext({ viewport: VIEWPORT, deviceScaleFactor: 2 * ZOOM, locale: "zh-CN", timezoneId: "Asia/Shanghai", colorScheme: look })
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
    await view.mouse.move(VIEWPORT.width / 2, 2)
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
