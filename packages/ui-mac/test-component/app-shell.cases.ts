// #1911 3A 设置与 ⌘K 的真组件用例:babel-preset-solid 编译真实组件,happy-dom 挂载,只断言用户看得到、
// 点得到的结果。独立进程运行(mock.module("solid-js") 会污染同进程其它文件),宿主见 src/renderer/subprocess-cases.test.ts。
//
// 反向验证(实测):settings-store 失败分支把这一行的在途改动丢掉 ⇒「失败保留选择」那条转红;外壳 keepAlive 去掉 chat ⇒
// 「对话工作区隐藏不卸载」那条转红;自动化面板里放回冻结 `useServer()` ⇒「挂进新外壳」那条转红。
import { afterEach, beforeEach, describe, expect, mock, test } from "bun:test"
import { transformAsync } from "@babel/core"
import presetTypescript from "@babel/preset-typescript"
import { GlobalRegistrator } from "@happy-dom/global-registrator"
import presetSolid from "babel-preset-solid"

GlobalRegistrator.register()
const solid = await import("solid-js/dist/solid.js")
mock.module("solid-js", () => solid)
const solidWeb = await import("solid-js/web/dist/web.js")
mock.module("solid-js/web", () => solidWeb)
const solidStore = await import("solid-js/store/dist/store.js")
mock.module("solid-js/store", () => solidStore)
const { createRoot, createSignal } = solid
const { render } = solidWeb

Bun.plugin({
  name: "app-shell-component-tests",
  setup(builder) {
    builder.onLoad({ filter: /packages\/ui-mac\/src\/.*\.tsx$/ }, async (args) => {
      const transformed = await transformAsync(await Bun.file(args.path).text(), {
        filename: args.path,
        presets: [
          [presetSolid, { generate: "dom", hydratable: false }],
          [presetTypescript, { allExtensions: true, isTSX: true, onlyRemoveTypeImports: true }],
        ],
        sourceMaps: "inline",
      })
      return { contents: transformed?.code ?? "", loader: "js" }
    })
    // 定制中心经旧依赖链带进 Vite 的 `?worker&url` 导入;本用例不跑 worker,给一个空地址。
    builder.onResolve({ filter: /\?worker&url$/ }, (args) => ({ path: args.path, namespace: "worker-url-stub" }))
    builder.onLoad({ filter: /.*/, namespace: "worker-url-stub" }, () => ({ contents: 'export default ""', loader: "js" }))
    // 启动这一屏引用品牌图 PNG(Vite 里是资源地址);bun 没有 .png 的加载器,只跑引擎连接门这几条时会把它当 JS 解析。
    builder.onLoad({ filter: /\.png$/ }, (args) => ({ contents: `export default ${JSON.stringify(args.path)}`, loader: "js" }))
  },
})

const settings = await import("../src/renderer/features/settings/index")
const palette = await import("../src/renderer/features/command-palette/index")
const { CODEPUPPY_SETTINGS_DEFAULTS } = await import("../src/shared/settings-adapters")
// 共享的账户现值与登录态订阅是模块级的(与外壳导入的是同一个实例);头像菜单账户段的用例之间要清掉。
const accountState = await import("../src/renderer/account-summary")
const { resetAuthRecoveryForTests } = await import("../src/renderer/auth-recovery")
type CodePuppySettings = import("../src/shared/settings-adapters").CodePuppySettings
type SettingsStoreApi = import("../src/renderer/features/settings/settings-store").SettingsStoreApi

let host: HTMLDivElement
let dispose: (() => void) | undefined
const flush = (ms = 0) => new Promise((resolve) => setTimeout(resolve, ms))
const mount = (view: () => unknown) => {
  dispose = render(view as () => Element, host)
}
const text = (node: Element | null | undefined) => node?.textContent?.replace(/\s+/g, " ").trim() ?? ""
/** 一条完整的本机自动化任务(main 清单的形状)。 */
const SHELL_TASK = {
  nlText: "",
  schedule: { kind: "cron", expr: "0 9 * * *" },
  target: { projectDir: "/Users/me/app" },
  prompt: "检查 TODO",
  execution: "local",
  budget: { maxDurationMin: 15 },
  overlapPolicy: "skip",
  catchUpPolicy: "skip",
  notify: { system: true },
  enabled: true,
  createdAt: "2026-11-01T00:00:00.000Z",
  nextFireAt: null,
  running: false,
}
/** 外壳一挂上就读自动化清单(窄轨「自动化」上的个数);不关心自动化的格子给一份空清单。 */
const NO_AUTOMATIONS = {
  list: async () => ({ tasks: [], state: { pausedAll: false }, loginItem: false }),
  onEvent: () => () => {},
  cloudSync: async () => ({ schedules: [], pulled: { pulled: 0 } }),
}
const click = (node: Element | null | undefined) => (node as HTMLElement).dispatchEvent(new MouseEvent("click", { bubbles: true }))
const key = (node: Element | null | undefined, name: string) =>
  (node as HTMLElement).dispatchEvent(new KeyboardEvent("keydown", { key: name, bubbles: true, cancelable: true }))
const typeInto = (input: Element | null | undefined, value: string) => {
  const element = input as HTMLInputElement
  element.value = value
  element.dispatchEvent(new InputEvent("input", { bubbles: true, data: value }))
}

beforeEach(() => {
  host = document.createElement("div")
  document.body.appendChild(host)
})
afterEach(() => {
  dispose?.()
  dispose = undefined
  host.remove()
  document.body.innerHTML = ""
})

/** 假的设置权威:可控的读结果与一次性写失败;记录每一次写。 */
function fakeApi(read: Awaited<ReturnType<SettingsStoreApi["read"]>>) {
  let current: CodePuppySettings = read.ok ? read.value : CODEPUPPY_SETTINGS_DEFAULTS
  const calls: string[] = []
  const state = { failNext: false }
  const write = (kind: "update" | "repair") => async (change?: (value: CodePuppySettings) => CodePuppySettings) => {
    calls.push(kind)
    await flush()
    if (state.failNext) {
      state.failNext = false
      throw new Error("settings update failed: write-failed")
    }
    const base = kind === "repair" ? CODEPUPPY_SETTINGS_DEFAULTS : current
    current = change ? change(base) : base
    return { value: current, revision: String(calls.length) }
  }
  const api: SettingsStoreApi = {
    read: async () => read,
    update: write("update"),
    repair: write("repair"),
    subscribe: () => () => {},
  }
  return { api, calls, state, current: () => current }
}

const AGENT_ROW = "助手完成时通知"
const rowOf = (title: string) => [...host.querySelectorAll(".sr-row")].find((row) => text(row).startsWith(title))
const switchIn = (row: Element | undefined) => row?.querySelector("input") as HTMLInputElement | null

describe("设置页自动保存", () => {
  test("切换开关即保存:行尾依次显示正在保存 / 已保存,值写进权威", async () => {
    const fake = fakeApi({ ok: true, value: CODEPUPPY_SETTINGS_DEFAULTS, revision: "0" })
    const store = createRoot(() => settings.createSettingsStore(fake.api, { savedHintMs: 20 }))
    mount(() => settings.SettingsPage({ section: "notifications", store }))
    await flush(5)
    expect(rowOf(AGENT_ROW)).toBeDefined()
    const before = switchIn(rowOf(AGENT_ROW))!.checked
    click(switchIn(rowOf(AGENT_ROW)))
    expect(text(rowOf(AGENT_ROW)!.querySelector(".save"))).toBe("正在保存")
    await flush(5)
    expect(fake.calls).toEqual(["update"])
    expect(fake.current().notifications.agent).toBe(!before)
    expect(text(rowOf(AGENT_ROW)!.querySelector(".save.ok"))).toBe("已保存")
    await flush(40)
    expect(rowOf(AGENT_ROW)!.querySelector(".save")).toBeNull()
  })

  test("写入失败只标这一行并保留刚才的选择;重试重放同一个改动后保存成功", async () => {
    const fake = fakeApi({ ok: true, value: CODEPUPPY_SETTINGS_DEFAULTS, revision: "0" })
    const store = createRoot(() => settings.createSettingsStore(fake.api, { savedHintMs: 20 }))
    mount(() => settings.SettingsPage({ section: "notifications", store }))
    await flush(5)
    const before = switchIn(rowOf(AGENT_ROW))!.checked
    fake.state.failNext = true
    click(switchIn(rowOf(AGENT_ROW)))
    await flush(5)
    const failed = rowOf(AGENT_ROW)!
    expect(failed.classList.contains("is-error")).toBe(true)
    expect(text(failed.querySelector(".save.err"))).toBe("写入失败")
    expect(switchIn(failed)!.checked).toBe(!before)
    expect(fake.current().notifications.agent).toBe(before)
    click([...failed.querySelectorAll("button")].find((button) => text(button) === "重试"))
    await flush(5)
    expect(fake.calls).toEqual(["update", "update"])
    expect(fake.current().notifications.agent).toBe(!before)
    expect(rowOf(AGENT_ROW)!.classList.contains("is-error")).toBe(false)
  })

  test("本地设置损坏:显示默认值与恢复横幅;改一项即以默认值重基写回,横幅消失", async () => {
    const fake = fakeApi({ ok: false, code: "authority-invalid", revision: "r" })
    const store = createRoot(() => settings.createSettingsStore(fake.api, { savedHintMs: 20 }))
    mount(() => settings.SettingsPage({ section: "notifications", store }))
    await flush(5)
    expect(text(host)).toContain("本地设置已损坏")
    expect(switchIn(rowOf(AGENT_ROW))!.checked).toBe(CODEPUPPY_SETTINGS_DEFAULTS.notifications.agent)
    click(switchIn(rowOf(AGENT_ROW)))
    await flush(5)
    expect(fake.calls).toEqual(["repair"])
    expect(fake.current().notifications.agent).toBe(!CODEPUPPY_SETTINGS_DEFAULTS.notifications.agent)
    expect(text(host)).not.toContain("本地设置已损坏")
  })

  test("本地设置损坏时「恢复默认设置」显式覆写", async () => {
    const fake = fakeApi({ ok: false, code: "authority-invalid", revision: "r" })
    const store = createRoot(() => settings.createSettingsStore(fake.api))
    mount(() => settings.SettingsPage({ section: "general", store }))
    await flush(5)
    click([...host.querySelectorAll("button")].find((button) => text(button) === "恢复默认设置"))
    await flush(5)
    expect(fake.calls).toEqual(["repair"])
    expect(store.phase()).toBe("ready")
    expect(text(host)).not.toContain("本地设置已损坏")
  })

  // #2000 样张 #shell-settings:常规 = 行为 + 界面(语言);选了语言界面立刻换、记到 initI18n 读的那个键,行尾说已保存。
  test("常规:行为两行与语言;选 English 立刻换并记下", async () => {
    const stored: unknown[] = []
    ;(window as unknown as { api: unknown }).api = { storeSet: async (...args: unknown[]) => void stored.push(args) }
    const i18n = await import("../src/renderer/i18n")
    i18n.setLocale("zh")
    const fake = fakeApi({ ok: true, value: CODEPUPPY_SETTINGS_DEFAULTS, revision: "r" })
    const store = createRoot(() => settings.createSettingsStore(fake.api))
    mount(() => settings.SettingsPage({ section: "general", store }))
    await flush(5)
    expect([...host.querySelectorAll(".sr-row .t")].map(text)).toEqual(["回答进行中继续发送", "自动批准权限", "显示自定义助手", "更新后显示版本说明", "语言", "字号", "打开文件用"])
    const language = rowOf("语言")!
    expect(text(language.querySelector(".ui-select"))).toBe("简体中文")
    language.querySelector(".ui-select")!.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, cancelable: true, button: 0, pointerType: "mouse" }))
    await flush()
    click([...document.querySelectorAll("[role='option']")].find((node) => text(node) === "English"))
    await flush(5)
    expect(i18n.currentLocale()).toBe("en")
    expect(stored).toEqual([["opencode.global.dat", "language", "en"]])
    expect(text(rowOf("语言"))).toContain("已保存")
    i18n.setLocale("zh")
  })

  test("#2000 常规「回答进行中继续发送」:默认排队;点插入即保存为 steer", async () => {
    const fake = fakeApi({ ok: true, value: CODEPUPPY_SETTINGS_DEFAULTS, revision: "r" })
    const store = createRoot(() => settings.createSettingsStore(fake.api))
    mount(() => settings.SettingsPage({ section: "general", store }))
    await flush(5)
    const row = rowOf("回答进行中继续发送")!
    const items = [...row.querySelectorAll<HTMLElement>(".ui-seg [role='radio'], .ui-seg button")]
    expect(items.map((item) => [text(item), item.getAttribute("aria-checked") ?? String(item.hasAttribute("data-pressed"))])).toEqual([
      ["排队", "true"],
      ["插入", "false"],
    ])
    click(items[1])
    await flush(5)
    expect(fake.calls).toEqual(["update"])
    expect(fake.current().general.followup).toBe("steer")
    expect(text(rowOf("回答进行中继续发送"))).toContain("已保存")
  })

  // #2000 样张 #shell-settings 常规 › 界面「打开文件用」:系统默认 + 本机装了的编辑器(带它自己的图标);选了即保存 bundle id。
  test("#2000 常规「打开文件用」:系统默认与本机编辑器;选 Visual Studio Code 即保存,触发器带它的图标", async () => {
    ;(window as unknown as { api: unknown }).api = {
      installedEditors: async () => [
        { bundleId: "com.microsoft.VSCode", name: "Visual Studio Code", icon: "data:image/png;base64,AAAA" },
        { bundleId: "com.apple.dt.Xcode", name: "Xcode" },
      ],
    }
    const fake = fakeApi({ ok: true, value: CODEPUPPY_SETTINGS_DEFAULTS, revision: "r" })
    const store = createRoot(() => settings.createSettingsStore(fake.api))
    mount(() => settings.SettingsPage({ section: "general", store }))
    await flush(5)
    const trigger = () => rowOf("打开文件用")!.querySelector(".ui-select")!
    expect(text(trigger())).toBe("系统默认")
    trigger().dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, cancelable: true, button: 0, pointerType: "mouse" }))
    await flush()
    const options = [...document.querySelectorAll("[role='option']")]
    expect(options.map(text)).toEqual(["系统默认", "Visual Studio Code", "Xcode"])
    expect(options[1]!.querySelector("img")?.getAttribute("src")).toBe("data:image/png;base64,AAAA")
    click(options[1])
    await flush(5)
    expect(fake.calls).toEqual(["update"])
    expect(fake.current().general.openFilesWith).toBe("com.microsoft.VSCode")
    expect(text(trigger())).toBe("Visual Studio Code")
    expect(trigger().querySelector("img")?.getAttribute("src")).toBe("data:image/png;base64,AAAA")
  })

  // #2000 样张 #shell-settings:「自动批准权限」「字号」只在常规里(行为 / 界面),外观只剩浅色与深色;常规里改了即保存。
  test("#2000 常规里的「自动批准权限」与「字号」即改即存;外观不再重复字号", async () => {
    const fake = fakeApi({ ok: true, value: CODEPUPPY_SETTINGS_DEFAULTS, revision: "r" })
    const store = createRoot(() => settings.createSettingsStore(fake.api))
    mount(() => settings.SettingsPage({ section: "general", store }))
    await flush(5)
    click(switchIn(rowOf("自动批准权限")))
    await flush(5)
    expect(fake.current().permissions.autoApprove).toBe(true)
    click(rowOf("字号")!.querySelector('[aria-label="增加 字号"]'))
    await flush(5)
    expect(fake.current().appearance.fontSize).toBe(CODEPUPPY_SETTINGS_DEFAULTS.appearance.fontSize + 1)
    expect(fake.calls).toEqual(["update", "update"])
    dispose?.()
    mount(() => settings.SettingsPage({ section: "appearance", store, theme: { colorScheme: () => "light", setColorScheme: () => {} } }))
    await flush(5)
    expect([...host.querySelectorAll(".sr-row .t")].map(text)).toEqual(["浅色与深色"])
  })

  test("失败文案按结果码给出可读原因", () => {
    expect(settings.failureText(new Error("x: revision-conflict"))).toBe("设置刚被别处改过,请重试")
    expect(settings.failureText(new Error("boom"))).toBe("保存失败")
  })

  test("账户、模型、运行环境三节之间直接互切(六个方向):页头与正文都换成选中的那一节", async () => {
    const bodies = { account: "余额与近七日用量", models: "自带密钥与平台模型", runtimes: "本机组件" } as const
    const offs = (Object.keys(bodies) as (keyof typeof bodies)[]).map((id) =>
      settings.registerSettingsSlot(id, () => Object.assign(document.createElement("p"), { textContent: bodies[id] })),
    )
    try {
      const fake = fakeApi({ ok: true, value: CODEPUPPY_SETTINGS_DEFAULTS, revision: "0" })
      const store = createRoot(() => settings.createSettingsStore(fake.api))
      const [section, setSection] = createSignal<keyof typeof bodies>("account")
      mount(() => settings.SettingsPage({ get section() { return section() }, store }))
      await flush(5)
      for (const next of ["models", "runtimes", "account", "runtimes", "models", "account"] as const) {
        setSection(next)
        await flush()
        expect(text(host.querySelector("h1"))).toBe(settings.settingsSection(next).label)
        const body = text(host.querySelector("[data-settings-section]"))
        expect(body).toBe(bodies[next])
      }
    } finally {
      for (const off of offs) off()
    }
  })
})

describe("⌘K 搜索与命令", () => {
  const sources = (ran: string[]) => [
    {
      group: "设置" as const,
      items: () => [{ id: "set:appearance", group: "设置" as const, label: "外观", keywords: ["主题"], run: () => ran.push("appearance") }],
    },
    {
      group: "对话" as const,
      items: () => [
        { id: "ses:1", group: "对话" as const, label: "修复登录", sub: "app", run: () => ran.push("ses1") },
        { id: "ses:2", group: "对话" as const, label: "主题切换讨论", sub: "app", run: () => ran.push("ses2") },
      ],
    },
    {
      group: "项目文件" as const,
      // 假的文件搜索:只认得「主题」,其余返回空(像真的文件搜索一样不硬凑结果)。
      search: async (query: string) =>
        query === "主题" ? [{ id: `file:${query}`, group: "项目文件" as const, label: `${query}.ts`, run: () => ran.push(`file:${query}`) }] : [],
    },
  ]
  const input = () => document.querySelector(".ui-cmdk-q") as HTMLInputElement | null
  const options = () => [...document.querySelectorAll("[role=option]")]
  const ids = () => options().map((option) => option.getAttribute("data-palette-item"))

  test("输入即分组过滤,命中片段高亮;项目文件在输入停稳后出现;组按最佳匹配排(#1959)", async () => {
    const [open, setOpen] = createSignal(true)
    mount(() => palette.CommandPalette({ get open() { return open() }, onOpenChange: setOpen, sources: sources([]), debounceMs: 5 }))
    await flush()
    expect(ids()).toEqual(["set:appearance", "ses:1", "ses:2"])
    typeInto(input(), "主题")
    await flush(20)
    // 标题以「主题」开头的会话与文件排在只靠关键词命中的设置之前;同分按固定组序。
    expect(ids()).toEqual(["ses:2", "file:主题", "set:appearance"])
    expect(text(document.querySelector("[data-palette-item='ses:2'] mark"))).toBe("主题")
    expect([...document.querySelectorAll("[role=listbox] [role=group]")].map((group) => group.getAttribute("aria-label"))).toEqual(["对话", "项目文件", "设置"])
    expect(options()[0]!.getAttribute("aria-selected")).toBe("true")
  })

  test("上下键移动选中(回绕),回车先关面板再执行选中项", async () => {
    const ran: string[] = []
    const [open, setOpen] = createSignal(true)
    mount(() => palette.CommandPalette({ get open() { return open() }, onOpenChange: setOpen, sources: sources(ran), debounceMs: 5 }))
    await flush()
    expect(options()[0]!.getAttribute("aria-selected")).toBe("true")
    key(input(), "ArrowUp")
    expect(options()[2]!.getAttribute("aria-selected")).toBe("true")
    key(input(), "ArrowDown")
    key(input(), "ArrowDown")
    expect(options()[1]!.getAttribute("aria-selected")).toBe("true")
    key(input(), "Enter")
    expect(open()).toBe(false)
    await flush()
    expect(ran).toEqual(["ses1"])
  })

  test("没有匹配时说没有找到;Esc 关闭", async () => {
    const [open, setOpen] = createSignal(true)
    mount(() => palette.CommandPalette({ get open() { return open() }, onOpenChange: setOpen, sources: sources([]), debounceMs: 5 }))
    await flush()
    typeInto(input(), "zzzz")
    await flush(20)
    expect(options()).toHaveLength(0)
    expect(text(document.querySelector("[data-command-palette]"))).toContain("没有找到匹配的内容")
    key(input(), "Escape")
    await flush()
    expect(open()).toBe(false)
  })

  // U11:过去文件搜索还没回来、或者搜索出错,面板都说「没有找到匹配的内容」—— 用户以为真没有。
  test("U11 文件搜索没回来时说正在搜索;出错时说没能搜索项目文件并给「重试」,重试按钮留在原地转圈,搜到了就出结果", async () => {
    const [open, setOpen] = createSignal(true)
    const pending: Array<{ resolve: (items: readonly { id: string; group: "项目文件"; label: string; run: () => void }[]) => void; reject: (error: Error) => void }> = []
    const items = [
      { group: "项目文件" as const, search: () => new Promise<readonly { id: string; group: "项目文件"; label: string; run: () => void }[]>((resolve, reject) => pending.push({ resolve, reject })) },
    ]
    const body = () => text(document.querySelector("[data-command-palette]"))
    const retry = () => [...document.querySelectorAll("[data-command-palette] button")].find((button) => text(button) === "重试")
    mount(() => palette.CommandPalette({ get open() { return open() }, onOpenChange: setOpen, sources: items, debounceMs: 5 }))
    await flush()
    typeInto(input(), "pricing")
    await flush(20)
    expect(pending).toHaveLength(1)
    expect(body()).toContain("正在搜索")
    expect(body()).not.toContain("没有找到匹配的内容")
    pending[0]!.reject(new Error("ECONNRESET"))
    await flush(5)
    expect(body()).toContain("没能搜索项目文件")
    expect(body()).not.toContain("没有找到匹配的内容")
    expect(body()).not.toContain("ECONNRESET")
    click(retry())
    await flush(20)
    expect(pending).toHaveLength(2)
    expect(retry()?.getAttribute("aria-busy")).toBe("true")
    pending[1]!.resolve([{ id: "file:pricing", group: "项目文件", label: "pricing.ts", run: () => {} }])
    await flush(5)
    expect(ids()).toEqual(["file:pricing"])
    expect(retry()).toBeUndefined()
  })

  /**
   * happy-dom 没有 CSS 动画:关闭后 Kobalte 的面板停在「正在退场」。补一次退场结束让它真的卸载
   * (真窗口里由面板的退场动画结束触发);卸载后 Kobalte 在下一个宏任务里处理关闭时的焦点。
   */
  const settleClose = async () => {
    document.querySelector("[data-command-palette]")?.dispatchEvent(Object.assign(new Event("animationend"), { animationName: "" }))
    await flush(5)
    expect(document.querySelector("[data-command-palette]")).toBeNull()
  }
  /** 面板外、打开面板前用户所在的位置(例如输入框)。 */
  const outside = (tag: "button" | "textarea") => document.body.appendChild(document.createElement(tag))

  test("Esc 关闭:焦点回到打开面板前的位置,不落到页面根上(#1959)", async () => {
    const opener = outside("textarea")
    opener.focus()
    const [open, setOpen] = createSignal(false)
    mount(() => palette.CommandPalette({ get open() { return open() }, onOpenChange: setOpen, sources: sources([]), debounceMs: 5 }))
    setOpen(true)
    await flush(5)
    input()!.focus()
    expect(document.activeElement).toBe(input())
    key(input(), "Escape")
    await flush()
    expect(open()).toBe(false)
    await settleClose()
    expect(document.activeElement).toBe(opener)
  })

  test("回车执行原地动作后焦点回到原处;自己接管焦点的结果(打开会话)关闭后不被抢回(#1959)", async () => {
    const opener = outside("button")
    const composer = outside("textarea")
    const ran: string[] = []
    const items: Parameters<typeof palette.CommandPalette>[0]["sources"] = [
      { group: "快捷操作", items: () => [{ id: "cmd:act", group: "快捷操作", label: "原地动作", run: () => ran.push("act") }] },
      {
        group: "对话",
        items: () => [
          {
            id: "ses:open",
            group: "对话",
            label: "打开会话",
            claimsFocus: true,
            run: () => {
              ran.push("open")
              composer.focus()
            },
          },
        ],
      },
    ]
    const [open, setOpen] = createSignal(false)
    mount(() => palette.CommandPalette({ get open() { return open() }, onOpenChange: setOpen, sources: items, debounceMs: 5 }))

    opener.focus()
    setOpen(true)
    await flush(5)
    input()!.focus()
    typeInto(input(), "原地")
    await flush(5)
    key(input(), "Enter")
    await flush()
    await settleClose()
    expect(ran).toEqual(["act"])
    expect(document.activeElement).toBe(opener)

    setOpen(true)
    await flush(5)
    input()!.focus()
    typeInto(input(), "打开会话")
    await flush(5)
    key(input(), "Enter")
    await flush()
    await settleClose()
    expect(ran).toEqual(["act", "open"])
    expect(document.activeElement).toBe(composer)
  })

  test("关了马上又打开:上一次关闭推迟的还焦点不抢新一轮的焦点,也不丢打开面板前的位置(#1959 R1)", async () => {
    const opener = outside("textarea")
    opener.focus()
    let refocused = 0
    opener.addEventListener("focus", () => void (refocused += 1))
    const [open, setOpen] = createSignal(false)
    mount(() => palette.CommandPalette({ get open() { return open() }, onOpenChange: setOpen, sources: sources([]), debounceMs: 5 }))
    setOpen(true)
    await flush(5)
    input()!.focus()
    // Esc 关闭、面板卸载;Kobalte 的还焦点排在下一个宏任务里 —— 不等它,立刻再打开。
    key(input(), "Escape")
    document.querySelector("[data-command-palette]")?.dispatchEvent(Object.assign(new Event("animationend"), { animationName: "" }))
    expect(document.querySelector("[data-command-palette]")).toBeNull()
    setOpen(true)
    await flush(5)
    expect(refocused).toBe(0)
    input()!.focus()
    key(input(), "Escape")
    await flush()
    await settleClose()
    expect(document.activeElement).toBe(opener)
    expect(refocused).toBe(1)
  })
})

describe("窗口级输入框通道(#1959)", () => {
  test("请求只交给目标会话的输入框;离开对话模式即丢弃挂起的请求,回到对话也不抢焦点", async () => {
    const shell = await import("../src/renderer/shell/index")
    const channel = await import("../src/renderer/stores/composer-channel")
    shell.setShellMode("chat")
    const calls: string[] = []
    const composer = (sessionID: string) => ({
      target: { kind: "session" as const, sessionID },
      focus: () => void calls.push(`focus:${sessionID}`),
      openModelPicker: () => void calls.push(`model:${sessionID}`),
    })
    const offOld = channel.registerComposer(composer("old"))
    // ⌘K 打开新会话:登记工作区的那段等待里旧会话的输入框还挂着,请求不归它。
    channel.requestComposer("focus", { kind: "session", sessionID: "new" })
    expect(calls).toEqual([])
    const offNew = channel.registerComposer(composer("new"))
    expect(calls).toEqual(["focus:new"])
    offNew()

    channel.requestComposer("focus", { kind: "session", sessionID: "later" })
    shell.setShellMode("settings")
    shell.setShellMode("chat")
    const offLater = channel.registerComposer(composer("later"))
    expect(calls).toEqual(["focus:new"])
    offLater()
    offOld()
  })

  test("离开对话之后才到的请求(⌘K 打开会话的等待在切到设置之后才结束)直接丢弃,回到对话也不执行(R1)", async () => {
    const shell = await import("../src/renderer/shell/index")
    const channel = await import("../src/renderer/stores/composer-channel")
    shell.setShellMode("chat")
    const calls: string[] = []
    shell.setShellMode("settings")
    channel.requestComposer("focus", { kind: "session", sessionID: "late" })
    shell.setShellMode("chat")
    const off = channel.registerComposer({
      target: { kind: "session", sessionID: "late" },
      focus: () => void calls.push("focus"),
      openModelPicker: () => void calls.push("model"),
    })
    expect(calls).toEqual([])
    off()
  })
})

describe("外壳", () => {
  test("窄栏切模式:对话工作区离开时隐藏不卸载;设置页标题随分区;左栏「搜索」打开 ⌘K 且能搜到设置项", async () => {
    // 外壳挂载时读的窗口能力:账户状态、设置权威、已装扩展。只给到这条路径用得到的部分。
    ;(window as unknown as { api: unknown }).api = {
      automations: NO_AUTOMATIONS,
      auth: { subscribe: () => () => {}, getState: async () => ({ signedIn: false }) },
      settings: { read: async () => ({ ok: true, value: CODEPUPPY_SETTINGS_DEFAULTS, revision: "0" }) },
      ext: { listInstalls: async () => ({ global: [], project: [] }) },
      activity: { snapshot: async () => ({ revision: 0, items: [] }), onUpdate: () => () => {}, cancel: async () => ({ ok: true }) },
    }
    const { CommandProvider } = await import("../src/renderer/stores/commands")
    const { ThemeProvider } = await import("../src/renderer/stores/theme")
    const shell = await import("../src/renderer/shell/index")
    const project = {
      id: "p1",
      worktree: "/work/app",
      name: "app",
      directories: ["/work/app"],
      sessions: [{ id: "s1", title: "修复登录", directory: "/work/app", projectID: "p1", updated: Date.now() }],
      loaded: true,
    }
    const projects = { store: { projects: [project], ready: true, error: false }, reload: async () => {} } as never
    const opened: string[] = []
    mount(() =>
      CommandProvider({
        mac: true,
        get children() {
          return ThemeProvider({
            defaultThemeId: "codepuppy",
            get children() {
              return shell.AppShell({
                projects,
                server: () => undefined,
                directory: () => "/work/app",
                chat: () => {
                  const node = document.createElement("div")
                  node.setAttribute("data-test-chat", "")
                  node.textContent = "草稿还在"
                  return node
                },
                onOpenSession: (session) => opened.push(session.id),
                onNewChat: () => {},
                onOpenProject: () => {},
                railApi: { login() {}, logout() {}, openLink() {}, checkUpdates() {}, installUpdate() {}, subscribeUpdater: () => () => {} },
              })
            },
          })
        },
      }),
    )
    await flush(5)
    const railButton = (label: string) => host.querySelector(`.rail [aria-label="${label}"]`)
    const chat = () => host.querySelector("[data-test-chat]")
    expect(railButton("对话")!.getAttribute("aria-current")).toBe("page")
    expect(text(host.querySelector(".tb-title"))).toBe("对话")
    expect(text(host.querySelector(".box"))).toContain("修复登录")
    const chatNode = chat()
    expect(chatNode).not.toBeNull()

    click(railButton("设置"))
    await flush(5)
    expect(railButton("设置")!.getAttribute("aria-current")).toBe("page")
    expect(text(host.querySelector(".tb-title"))).toBe("设置 › 常规")
    expect(chat()).toBe(chatNode)
    expect((chat()!.closest(".ui-shell-slot") as HTMLElement).hidden).toBe(true)

    click(railButton("对话"))
    await flush(5)
    expect(chat()).toBe(chatNode)
    expect((chat()!.closest(".ui-shell-slot") as HTMLElement).hidden).toBe(false)

    click([...host.querySelectorAll("button")].find((button) => text(button).startsWith("搜索")))
    await flush(5)
    const input = document.querySelector(".ui-cmdk-q")
    expect(input).not.toBeNull()
    typeInto(input, "修复")
    await flush(5)
    key(input, "Enter")
    await flush(5)
    expect(opened).toEqual(["s1"])
  })

  test("执行反馈 AC-14:在对话草稿里按 ⌘K,焦点同一拍落进搜索框;立即粘贴的中文进搜索框、草稿不变;Esc 回草稿,回车交结果定位", async () => {
    ;(window as unknown as { api: unknown }).api = {
      automations: NO_AUTOMATIONS,
      auth: { subscribe: () => () => {}, getState: async () => ({ signedIn: false }) },
      settings: { read: async () => ({ ok: true, value: CODEPUPPY_SETTINGS_DEFAULTS, revision: "0" }) },
      ext: { listInstalls: async () => ({ global: [], project: [] }) },
      activity: { snapshot: async () => ({ revision: 0, items: [] }), onUpdate: () => () => {}, cancel: async () => ({ ok: true }) },
    }
    const { CommandProvider } = await import("../src/renderer/stores/commands")
    const { ThemeProvider } = await import("../src/renderer/stores/theme")
    const shell = await import("../src/renderer/shell/index")
    const project = {
      id: "p1",
      worktree: "/work/app",
      name: "app",
      directories: ["/work/app"],
      sessions: [{ id: "s1", title: "修复登录", directory: "/work/app", projectID: "p1", updated: Date.now() }],
      loaded: true,
    }
    const projects = { store: { projects: [project], ready: true, error: false }, reload: async () => {} } as never
    const opened: string[] = []
    const draft = document.createElement("textarea")
    draft.setAttribute("aria-label", "会话输入框")
    draft.value = "原草稿内容"
    mount(() =>
      CommandProvider({
        mac: true,
        get children() {
          return ThemeProvider({
            defaultThemeId: "codepuppy",
            get children() {
              return shell.AppShell({
                projects,
                server: () => undefined,
                directory: () => "/work/app",
                chat: () => draft,
                onOpenSession: (session) => opened.push(session.id),
                onNewChat: () => {},
                onOpenProject: () => {},
                railApi: { login() {}, logout() {}, openLink() {}, checkUpdates() {}, installUpdate() {}, subscribeUpdater: () => () => {} },
              })
            },
          })
        },
      }),
    )
    await flush(5)
    const shortcut = () =>
      draft.dispatchEvent(new KeyboardEvent("keydown", { key: "k", metaKey: true, bubbles: true, cancelable: true }))
    // 浏览器把粘贴落在此刻的焦点元素上:先派发 paste,再按默认动作写进去。
    const pasteChinese = (value: string) => {
      const target = document.activeElement as HTMLElement
      target.dispatchEvent(new Event("paste", { bubbles: true, cancelable: true }))
      typeInto(target, value)
      return target
    }
    draft.focus()
    shortcut()
    const input = document.querySelector(".ui-cmdk-q") as HTMLInputElement
    expect(input).not.toBeNull()
    // 同一拍(不等任何定时器)焦点已在搜索框。
    expect(document.activeElement).toBe(input)
    expect(pasteChinese("修复")).toBe(input)
    expect(input.value).toBe("修复")
    expect(draft.value).toBe("原草稿内容")
    await flush(5)
    expect(document.activeElement).toBe(input)
    key(input, "Escape")
    await flush(5)
    // 真窗口里由退场动画结束触发卸载;卸载后 Kobalte 在下一个宏任务里还焦点。
    document.querySelector("[data-command-palette]")?.dispatchEvent(Object.assign(new Event("animationend"), { animationName: "" }))
    await flush(5)
    expect(document.querySelector(".ui-cmdk-q")).toBeNull()
    expect(document.activeElement).toBe(draft)
    expect(draft.value).toBe("原草稿内容")

    shortcut()
    expect(document.activeElement).toBe(document.querySelector(".ui-cmdk-q"))
    const again = pasteChinese("修复") as HTMLInputElement
    await flush(5)
    key(again, "Enter")
    await flush(5)
    expect(opened).toEqual(["s1"])
    expect(draft.value).toBe("原草稿内容")
  })

  test("自动化与定制中心在新外壳的主区里挂得上(不在旧 AppInterface 里,也不借冻结 provider)", async () => {
    // 没列出的窗口能力一律给「空回答」:订阅类返回撤销函数,其余异步返回 undefined。本条只看两个面板挂没挂进主区。
    const permissive = (name: string): unknown =>
      new Proxy(function () {}, {
        get: (_target, prop) => (prop === "then" ? undefined : permissive(String(prop))),
        apply: () => (/^(subscribe|on[A-Z])/.test(name) ? () => {} : Promise.resolve(undefined)),
      })
    const stub = (explicit: Record<string, unknown>): unknown =>
      new Proxy(explicit, {
        get: (target, prop) => {
          const value = target[String(prop)]
          if (value === undefined) return prop === "then" ? undefined : permissive(String(prop))
          return value && typeof value === "object" && !Array.isArray(value) ? stub(value as Record<string, unknown>) : value
        },
      })
    ;(window as unknown as { api: unknown }).api = stub({
      auth: { subscribe: () => () => {}, getState: async () => ({ status: "logged-out", mode: "byok" }) },
      settings: { read: async () => ({ ok: true, value: CODEPUPPY_SETTINGS_DEFAULTS, revision: "0" }) },
      ext: { listInstalls: async () => ({ global: [], project: [] }) },
      activity: { snapshot: async () => ({ revision: 0, items: [] }), onUpdate: () => () => {}, cancel: async () => ({ ok: true }) },
      automations: {
        list: async () => ({ tasks: [], state: { pausedAll: false }, loginItem: false }),
        onEvent: () => () => {},
        loginItem: async () => ({ openAtLogin: false }),
        cloudSync: async () => ({ schedules: [], pulled: { pulled: 0 } }),
      },
    })
    const { MemoryRouter, Route } = await import("@solidjs/router")
    const { CommandProvider } = await import("../src/renderer/stores/commands")
    const { ThemeProvider } = await import("../src/renderer/stores/theme")
    const shell = await import("../src/renderer/shell/index")
    shell.setShellMode("chat")
    const projects = { store: { projects: [], ready: true, error: false }, reload: async () => {} } as never
    const view = () =>
      CommandProvider({
        mac: true,
        get children() {
          return ThemeProvider({
            defaultThemeId: "codepuppy",
            get children() {
              return shell.AppShell({
                projects,
                server: () => undefined,
                directory: () => undefined,
                chat: () => document.createElement("div"),
                onOpenSession: () => {},
                onNewChat: () => {},
                onOpenProject: () => {},
                railApi: { login() {}, logout() {}, openLink() {}, checkUpdates() {}, installUpdate() {}, subscribeUpdater: () => () => {} },
              })
            },
          })
        },
      })
    mount(() => MemoryRouter({ get children() { return Route({ path: "*", component: view }) } }))
    await flush(5)
    const railButton = (label: string) => host.querySelector(`.rail [aria-label="${label}"]`)

    click(railButton("自动化"))
    await flush(20)
    const automations = host.querySelector('.ui-shell-slot[data-mode="automations"]')
    // [#1908] 页面根是外壳主区宿主的直接子节点(不经 Portal 包一层、不 fixed 盖在外壳上)。
    expect(automations?.querySelector('.ui-feature-host[data-feature="automations"] > [data-top-level-page="automation"]')).not.toBeNull()

    click(railButton("定制中心"))
    await flush(20)
    const extensions = host.querySelector('.ui-shell-slot[data-mode="extensions"]')
    expect(extensions?.querySelector('.ui-feature-host[data-feature="extensions"] > [data-top-level-page="hub"]')).not.toBeNull()
    // 停在连接器页:页头是标题与这一页的搜索框,标题下不再有说明副标题(0.3.7 r2,frames.html#hub-skills-list)。
    // 侧栏展开时分类只在左栏(主区不再给第二套页签,#1908),「连接器」这个词因此从左栏读,不从主区读。
    expect((extensions?.querySelector('input[type="search"]') as HTMLInputElement | null)?.placeholder).toBe("搜索连接器")
    expect(extensions?.querySelector(".codepuppy-ext-ph-desc")).toBeNull()
    expect(extensions?.querySelector(".codepuppy-ext-tabs")).toBeNull()
    expect(text(host.querySelector('aside.cs[aria-label="定制中心"]'))).toContain("连接器")
  })

  test("⌘K「扩展」列包的显示名(不列包键与包内组件);回车切到定制中心并打开那个包的管理页", async () => {
    const HASH = "0123456789abcdef0123456789abcdef"
    const permissive = (name: string): unknown =>
      new Proxy(function () {}, {
        get: (_target, prop) => (prop === "then" ? undefined : permissive(String(prop))),
        apply: () => (/^(subscribe|on[A-Z])/.test(name) ? () => {} : Promise.resolve(undefined)),
      })
    const stub = (explicit: Record<string, unknown>): unknown =>
      new Proxy(explicit, {
        get: (target, prop) => {
          const value = target[String(prop)]
          if (value === undefined) return prop === "then" ? undefined : permissive(String(prop))
          return value && typeof value === "object" && !Array.isArray(value) ? stub(value as Record<string, unknown>) : value
        },
      })
    const receipt = (type: string, name: string) => ({ id: `${type}:${name}`, name, type, scope: "global", installedAt: "2026-12-06T00:00:00.000Z", origin: "catalog" })
    const devtools = {
      packageId: "package:chrome-devtools", installedGraphDigest: "sha256:" + "a".repeat(64), displayName: "Chrome DevTools", rootComponentName: "chrome-devtools",
      version: null, origin: "catalog", desiredState: "enabled",
      components: [{ componentId: "mcp:chrome-devtools", kind: "mcp", name: "chrome-devtools", required: true, desiredState: "enabled" }],
    }
    ;(window as unknown as { api: unknown }).api = stub({
      auth: { subscribe: () => () => {}, getState: async () => ({ status: "logged-out", mode: "byok" }) },
      settings: { read: async () => ({ ok: true, value: CODEPUPPY_SETTINGS_DEFAULTS, revision: "0" }) },
      activity: { snapshot: async () => ({ revision: 0, items: [] }), onUpdate: () => () => {}, cancel: async () => ({ ok: true }) },
      toolPolicy: { inventory: async () => ({ ok: false, reason: "fixture" }) },
      ext: {
        listInstalls: async () => ({ global: [receipt("bundle", HASH), receipt("mcp", "chrome-devtools"), receipt("mcp", "git")], project: [], warnings: [] }),
        installedPackages: async () => ({ ok: true, packages: [devtools] }),
        packageDetail: async () => null,
        installedCapabilities: async (packageId: string) => ({
          packageId, scope: "global", presentation: { displayName: "Chrome DevTools", version: "" },
          components: [{ componentId: "mcp:chrome-devtools", kind: "mcp", name: "chrome-devtools" }], cloudEntries: [], secretNeeds: [],
        }),
        packageAuthorization: async (packageId: string) => ({ ok: true, packageId, items: [] }),
        hubView: async () => ({ directory: "/work/app", rows: [], warnings: [] }),
        inventoryView: async () => ({ catalogVersion: null, catalogChannel: null, rows: [], warnings: [] }),
        remoteCatalog: async () => ({ source: "none" }),
        nativeSources: async () => ({ ok: true, rows: [] }),
        factorySkillIds: async () => [],
        sessionGrants: async () => ({ grants: [] }),
        advisoryActive: async () => ({ ids: [], fresh: true }),
        hostCode: { view: async () => ({ ok: true, value: [] }) },
        onHubViewChanged: () => () => {},
      },
    })
    const { MemoryRouter, Route } = await import("@solidjs/router")
    const { CommandProvider } = await import("../src/renderer/stores/commands")
    const { ThemeProvider } = await import("../src/renderer/stores/theme")
    const shell = await import("../src/renderer/shell/index")
    shell.setShellMode("settings")
    const projects = { store: { projects: [], ready: true, error: false }, reload: async () => {} } as never
    const view = () =>
      CommandProvider({
        mac: true,
        get children() {
          return ThemeProvider({
            defaultThemeId: "codepuppy",
            get children() {
              return shell.AppShell({
                projects,
                server: () => undefined,
                directory: () => "/work/app",
                chat: () => document.createElement("div"),
                onOpenSession: () => {},
                onNewChat: () => {},
                onOpenProject: () => {},
                railApi: { login() {}, logout() {}, openLink() {}, checkUpdates() {}, installUpdate() {}, subscribeUpdater: () => () => {} },
              })
            },
          })
        },
      })
    mount(() => MemoryRouter({ get children() { return Route({ path: "*", component: view }) } }))
    await flush(5)
    const railButton = (label: string) => host.querySelector(`.rail [aria-label="${label}"]`)
    expect(railButton("设置")!.getAttribute("aria-current")).toBe("page")

    document.dispatchEvent(new KeyboardEvent("keydown", { key: "k", metaKey: true, bubbles: true, cancelable: true }))
    await flush(20)
    const input = document.querySelector(".ui-cmdk-q")
    expect(input).not.toBeNull()
    const extensionOptions = () => [...document.querySelectorAll('[role=option][data-palette-item^="extension:"]')]
    expect(extensionOptions().map((option) => option.getAttribute("data-palette-item"))).toEqual(["extension:package:global:package:chrome-devtools", "extension:mcp:git"])
    expect(extensionOptions().map((option) => text(option)).join(" ")).not.toContain(HASH)
    expect(text(extensionOptions()[0])).toContain("Chrome DevTools")

    // 用完整的包名:面板也按子序列打分,短词可能顺带命中别的分组。
    typeInto(input, "Chrome DevTools")
    await flush(20)
    expect([...document.querySelectorAll("[role=option]")].map((option) => option.getAttribute("data-palette-item"))).toEqual(["extension:package:global:package:chrome-devtools"])
    key(input, "Enter")
    await flush(30)
    expect(railButton("定制中心")!.getAttribute("aria-current")).toBe("page")
    const extensions = host.querySelector('.ui-shell-slot[data-mode="extensions"]')
    expect(extensions?.querySelector('[data-package-detail="package:chrome-devtools"]')).not.toBeNull()
    expect(text(extensions?.querySelector("[data-manage-heading]"))).toBe("Chrome DevTools")
  })

  test("从设置页经「查看」或项目信任打开定制中心(setExtHubOpen / toggleExtHub):外壳切到定制中心模式,设置页让位", async () => {
    const permissive = (name: string): unknown =>
      new Proxy(function () {}, {
        get: (_target, prop) => (prop === "then" ? undefined : permissive(String(prop))),
        apply: () => (/^(subscribe|on[A-Z])/.test(name) ? () => {} : Promise.resolve(undefined)),
      })
    const stub = (explicit: Record<string, unknown>): unknown =>
      new Proxy(explicit, {
        get: (target, prop) => {
          const value = target[String(prop)]
          if (value === undefined) return prop === "then" ? undefined : permissive(String(prop))
          return value && typeof value === "object" && !Array.isArray(value) ? stub(value as Record<string, unknown>) : value
        },
      })
    ;(window as unknown as { api: unknown }).api = stub({
      auth: { subscribe: () => () => {}, getState: async () => ({ status: "logged-out", mode: "byok" }) },
      settings: { read: async () => ({ ok: true, value: CODEPUPPY_SETTINGS_DEFAULTS, revision: "0" }) },
      ext: { listInstalls: async () => ({ global: [], project: [], warnings: [] }), installedPackages: async () => ({ ok: true, packages: [] }) },
      activity: { snapshot: async () => ({ revision: 0, items: [] }), onUpdate: () => () => {}, cancel: async () => ({ ok: true }) },
    })
    const { MemoryRouter, Route } = await import("@solidjs/router")
    const { CommandProvider } = await import("../src/renderer/stores/commands")
    const { ThemeProvider } = await import("../src/renderer/stores/theme")
    const shell = await import("../src/renderer/shell/index")
    const hub = await import("../src/renderer/extensions/ext-hub-state")
    shell.setShellMode("settings")
    const projects = { store: { projects: [], ready: true, error: false }, reload: async () => {} } as never
    const view = () =>
      CommandProvider({
        mac: true,
        get children() {
          return ThemeProvider({
            defaultThemeId: "codepuppy",
            get children() {
              return shell.AppShell({
                projects,
                server: () => undefined,
                directory: () => "/work/app",
                chat: () => document.createElement("div"),
                onOpenSession: () => {},
                onNewChat: () => {},
                onOpenProject: () => {},
                railApi: { login() {}, logout() {}, openLink() {}, checkUpdates() {}, installUpdate() {}, subscribeUpdater: () => () => {} },
              })
            },
          })
        },
      })
    mount(() => MemoryRouter({ get children() { return Route({ path: "*", component: view }) } }))
    await flush(5)
    const railButton = (label: string) => host.querySelector(`.rail [aria-label="${label}"]`)
    const inExtensions = () => {
      expect(shell.shellMode()).toBe("extensions")
      expect(railButton("定制中心")!.getAttribute("aria-current")).toBe("page")
      expect(railButton("设置")!.getAttribute("aria-current")).toBeNull()
      expect(host.querySelector('.ui-shell-slot[data-mode="extensions"] [data-top-level-page="hub"]')).not.toBeNull()
    }
    expect(shell.shellMode()).toBe("settings")

    // 「未恢复问题 → 查看」(ext-ipc 的常驻提示)与项目信任提示都走 setExtHubOpen(true)。
    hub.setExtHubOpen(true)
    await flush(20)
    inExtensions()

    shell.setShellMode("settings")
    await flush(5)
    expect(shell.shellMode()).toBe("settings")
    hub.toggleExtHub()
    await flush(20)
    inExtensions()
  })

  test("设置页的账户、模型、记忆、运行环境四节挂的是 3C 的页面(不是占位),页头只有一个", async () => {
    const permissive = (name: string): unknown =>
      new Proxy(function () {}, {
        get: (_target, prop) => (prop === "then" ? undefined : permissive(String(prop))),
        apply: () => (/^(subscribe|on[A-Z])/.test(name) ? () => {} : Promise.resolve(undefined)),
      })
    const stub = (explicit: Record<string, unknown>): unknown =>
      new Proxy(explicit, {
        get: (target, prop) => {
          const value = target[String(prop)]
          if (value === undefined) return prop === "then" ? undefined : permissive(String(prop))
          return value && typeof value === "object" && !Array.isArray(value) ? stub(value as Record<string, unknown>) : value
        },
      })
    ;(window as unknown as { api: unknown }).api = stub({
      auth: { subscribe: () => () => {}, getState: async () => ({ status: "signed-out", mode: "platform" }) },
      settings: { read: async () => ({ ok: true, value: CODEPUPPY_SETTINGS_DEFAULTS, revision: "0" }) },
      ext: { listInstalls: async () => ({ global: [], project: [] }) },
      activity: { snapshot: async () => ({ revision: 0, items: [] }), onUpdate: () => () => {}, cancel: async () => ({ ok: true }) },
      extensionStorage: { snapshot: async () => ({ state: "ready", result: { code: "ok", blobsTotal: 3204, sweepableCount: 12, sweptCount: 0, keptByGrace: 4, warningCount: 0 } }) },
      memory: { list: async () => [], onChange: () => () => {} },
      runtimes: { status: async () => [{ id: "cli", state: "unsupported", detail: "这个版本不提供命令行工具", actions: [] }], onChange: () => () => {} },
      models: { catalog: async () => ({ pricingBasisModelId: "flash", platformModels: [], byokProviders: [] }), subscribeCatalog: () => () => {} },
      providers: { keyStatus: async () => ({}) },
      account: { summary: async () => ({ error: "not-authenticated" }), dailyUsage: async () => ({ error: "not-authenticated" }), transactions: async () => ({ error: "not-authenticated" }) },
    })
    const { CommandProvider } = await import("../src/renderer/stores/commands")
    const { ThemeProvider } = await import("../src/renderer/stores/theme")
    const { MemoryRouter, Route } = await import("@solidjs/router")
    const shell = await import("../src/renderer/shell/index")
    const projects = { store: { projects: [], ready: true, error: false }, reload: async () => {} } as never
    const view = () =>
      CommandProvider({
        mac: true,
        get children() {
          return ThemeProvider({
            defaultThemeId: "codepuppy",
            get children() {
              return shell.AppShell({
                projects,
                server: () => undefined,
                directory: () => "/work/app",
                chat: () => document.createElement("div"),
                onOpenSession: () => {},
                onNewChat: () => {},
                onOpenProject: () => {},
                railApi: { login() {}, logout() {}, openLink() {}, checkUpdates() {}, installUpdate() {}, subscribeUpdater: () => () => {} },
              })
            },
          })
        },
      })
    mount(() => MemoryRouter({ get children() { return Route({ path: "*", component: view }) } }))
    const page = () => host.querySelector('.ui-shell-slot[data-mode="settings"]')
    for (const section of ["account", "models", "memory", "runtimes"] as const) {
      shell.openSettingsSection(section)
      await flush(30)
      expect(text(page())).not.toContain("这一节的内容还在加载")
      expect(page()!.querySelectorAll("h1").length).toBe(1)
    }
    expect(text(page())).toContain("这个版本不提供命令行工具")
    shell.openSettingsSection("memory")
    await flush(30)
    // 可回收缓存只出现一次(3C 的那组;设置页自己的扩展存储组只在没挂 3C 页时兜底)。
    expect(text(page()).split("3,204").length - 1).toBe(1)
    shell.openSettingsSection("account")
    await flush(30)
    expect(text(page())).toContain("登录后可以查看账户与用量")
  })
})

describe("对话左栏", () => {
  const session = (id: string, title: string, directory: string) => ({ id, title, directory, projectID: "p_" + directory, updated: 1 })
  const project = (worktree: string, sessions: ReturnType<typeof session>[]) => ({
    id: "p_" + worktree,
    worktree,
    name: worktree.split("/").pop()!,
    directories: [worktree],
    sessions,
    loaded: true,
  })
  /** 假的项目 store:只记录改名请求。 */
  function fakeProjects(projects: ReturnType<typeof project>[]) {
    const renames: Array<[string, string]> = []
    const api = {
      store: { projects, ready: true, error: false },
      reload: async () => {},
      renameSession: async (id: string, title: string) => {
        renames.push([id, title])
        return true
      },
      copySession: async () => undefined,
      deleteSession: async () => true,
    }
    return { api: api as never, renames }
  }
  /** Kobalte 菜单在指针按下时打开、在指针抬起时选中(与真实点击同一顺序)。 */
  const press = (node: Element | null | undefined) => {
    node!.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, cancelable: true, button: 0, pointerType: "mouse" }))
    node!.dispatchEvent(new PointerEvent("pointerup", { bubbles: true, cancelable: true, button: 0, pointerType: "mouse" }))
    click(node)
  }
  const menuItem = (label: string) => [...document.querySelectorAll('[role="menuitem"]')].find((node) => text(node) === label)
  // happy-dom 没有动画事件,关闭的 Kobalte 弹窗留在 DOM 里带 data-closed;只看打开着的那一个。
  const openDialog = () => document.querySelector(".ui-dialog:not([data-closed])")
  const dialogButton = (label: string) => [...(openDialog()?.querySelectorAll("button") ?? [])].find((node) => text(node) === label)
  const nameInput = () => openDialog()?.querySelector<HTMLInputElement>("input") ?? null

  test("改名弹窗:点「取消」或按 Esc 不保存编辑值(焦点离开输入框也不算确认);只有回车或「保存」才保存", async () => {
    const shell = await import("../src/renderer/shell/index")
    const fake = fakeProjects([project("/work/app", [session("s1", "原来的名字", "/work/app")])])
    mount(() => shell.ChatSidebar({ projects: fake.api, onOpenSession: () => {}, onNewChat: () => {}, onOpenProject: () => {}, onSearch: () => {} }))
    await flush(5)
    const openRename = async () => {
      press(host.querySelector('[aria-label="对话操作"]'))
      await flush(10)
      press(menuItem("重命名"))
      await flush(10)
      expect(nameInput()!.value).toBe("原来的名字")
    }

    // 点「取消」:真实浏览器里按下按钮先让输入框失焦,再触发按钮。
    await openRename()
    typeInto(nameInput(), "取消掉的名字")
    nameInput()!.dispatchEvent(new FocusEvent("blur"))
    click(dialogButton("取消"))
    await flush(10)
    expect(fake.renames).toEqual([])
    expect(openDialog() === null).toBe(true)

    // 按 Esc:同样只关闭,不保存。
    await openRename()
    typeInto(nameInput(), "按掉的名字")
    const escaped = nameInput()!
    key(escaped, "Escape")
    escaped.dispatchEvent(new FocusEvent("blur"))
    await flush(10)
    expect(fake.renames).toEqual([])
    expect(openDialog() === null).toBe(true)

    // 回车确认:保存一次。
    await openRename()
    typeInto(nameInput(), "回车的名字")
    key(nameInput(), "Enter")
    await flush(10)
    expect(fake.renames).toEqual([["s1", "回车的名字"]])

    // 「保存」按钮:保存一次(失焦本身不再额外保存)。
    await openRename()
    typeInto(nameInput(), "按钮的名字")
    nameInput()!.dispatchEvent(new FocusEvent("blur"))
    click(dialogButton("保存"))
    await flush(10)
    expect(fake.renames).toEqual([["s1", "回车的名字"], ["s1", "按钮的名字"]])
  })

  // #1927(DESIGN-v033-shell-layout-a11y §4.8):项目标题收起/展开、会话行缩进、打开收起项目里的会话会展开它。
  test("#1927 项目可收起:标题是带 aria-expanded 的按钮(菜单不嵌在里面);收起后不显示会话;打开它里面的会话就展开并滚到那一行", async () => {
    const sidebarState = await import("../src/renderer/sidebar/sidebar-state")
    const shell = await import("../src/renderer/shell/index")
    const fake = fakeProjects([
      project("/work/app", [session("s1", "修复登录", "/work/app")]),
      project("/work/site", [session("s2", "改首页", "/work/site")]),
    ])
    const [active, setActive] = createSignal<string | undefined>("s2")
    const scrolled: string[] = []
    const original = HTMLElement.prototype.scrollIntoView
    HTMLElement.prototype.scrollIntoView = function (this: HTMLElement) {
      scrolled.push(text(this.querySelector(".lbl") ?? this))
    }
    try {
      mount(() =>
        shell.ChatSidebar({ projects: fake.api, activeSessionId: active, onOpenSession: () => {}, onNewChat: () => {}, onOpenProject: () => {}, onSearch: () => {} }),
      )
      await flush(5)
      const titleOf = (name: string) => [...host.querySelectorAll<HTMLButtonElement>("button[aria-expanded]")].find((button) => text(button) === name)
      expect(titleOf("app")!.getAttribute("aria-expanded")).toBe("true")
      expect(titleOf("app")!.querySelector("[aria-label='app 的操作']")).toBeNull()
      expect(host.querySelector("[aria-label='app 的操作']")).not.toBeNull()
      const row = (label: string) => [...host.querySelectorAll(".cs-item")].find((item) => text(item.querySelector(".lbl")) === label)
      expect(row("修复登录")!.classList.contains("sub")).toBe(true)

      click(titleOf("app"))
      await flush(5)
      expect(titleOf("app")!.getAttribute("aria-expanded")).toBe("false")
      expect(row("修复登录")).toBeUndefined()
      expect(sidebarState.isProjectCollapsed("/work/app")).toBe(true)
      expect(row("改首页")).not.toBeUndefined()

      setActive("s1")
      await flush(5)
      expect(titleOf("app")!.getAttribute("aria-expanded")).toBe("true")
      expect(row("修复登录")).not.toBeUndefined()
      expect(scrolled).toContain("修复登录")
    } finally {
      HTMLElement.prototype.scrollIntoView = original
      sidebarState.setProjectCollapsed("/work/app", false)
    }
  })

  // R1 审计(Codex + Gemini):离开会话(新对话 / 首页)后再打开同一个会话,它所在的收起项目也要展开。
  test("#1927 离开会话再回到它:用户收起的项目在重新打开那个会话时照样展开并滚到那一行", async () => {
    const sidebarState = await import("../src/renderer/sidebar/sidebar-state")
    const shell = await import("../src/renderer/shell/index")
    const fake = fakeProjects([project("/work/app", [session("s1", "修复登录", "/work/app")])])
    const [active, setActive] = createSignal<string | undefined>("s1")
    const scrolled: string[] = []
    const original = HTMLElement.prototype.scrollIntoView
    HTMLElement.prototype.scrollIntoView = function (this: HTMLElement) {
      scrolled.push(text(this.querySelector(".lbl") ?? this))
    }
    try {
      mount(() =>
        shell.ChatSidebar({ projects: fake.api, activeSessionId: active, onOpenSession: () => {}, onNewChat: () => {}, onOpenProject: () => {}, onSearch: () => {} }),
      )
      await flush(5)
      const title = () => [...host.querySelectorAll<HTMLButtonElement>("button[aria-expanded]:not([aria-haspopup])")].find((button) => text(button) === "app")!
      click(title())
      await flush(5)
      expect(title().getAttribute("aria-expanded")).toBe("false")
      setActive(undefined)
      await flush(5)
      expect(title().getAttribute("aria-expanded")).toBe("false")
      scrolled.length = 0
      setActive("s1")
      await flush(5)
      expect(title().getAttribute("aria-expanded")).toBe("true")
      expect(scrolled).toContain("修复登录")
    } finally {
      HTMLElement.prototype.scrollIntoView = original
      sidebarState.setProjectCollapsed("/work/app", false)
    }
  })

  test("#1927 同名项目消歧:重名显示「名称 · 父目录名」,父目录也重名退到完整路径;已归档用同一规则", async () => {
    const shell = await import("../src/renderer/shell/index")
    const fake = fakeProjects([
      project("/a/client/app", [session("s1", "一", "/a/client/app")]),
      project("/b/server/app", [session("s2", "二", "/b/server/app")]),
      project("/c/web/site", [session("s3", "三", "/c/web/site")]),
      project("/d/web/site", [session("s4", "四", "/d/web/site")]),
      project("/e/docs", [session("s5", "五", "/e/docs")]),
    ])
    mount(() => shell.ChatSidebar({ projects: fake.api, onOpenSession: () => {}, onNewChat: () => {}, onOpenProject: () => {}, onSearch: () => {} }))
    await flush(5)
    // 菜单触发按钮也带 aria-expanded(还带 aria-haspopup);项目标题按钮不带。
    const titles = [...host.querySelectorAll("button[aria-expanded]:not([aria-haspopup])")].map((button) => text(button))
    expect(titles).toEqual(["app · client", "app · server", "/c/web/site", "/d/web/site", "docs"])
    expect(shell.archivedProjects(new Set(["/a/client/app", "/b/server/app", "/e/docs"])).map((entry) => entry.name)).toEqual([
      "app · client",
      "app · server",
      "docs",
    ])
  })

  // #2000 样张 #shell-chat:品牌标与「Code Puppy」;「项目」一组(+ 添加项目);行尾多久以前 / 转圈;超过 5 个收成「显示另外 N 个」。
  // owner 0.3.5 实机:「Code Puppy 这个项目在左边栏怎么没有了呢。很多session 都是裸着的没有落在项目中。」—— 默认工作区
  // (磁盘上是 ~/code-puppy)是「项目」里的「Code Puppy」,它的对话缩进在它下面,不另起一组光秃秃的「对话」。
  test("#2000 左栏:品牌头;默认工作区是「项目」里的「Code Puppy」,对话在它下面;行尾时间与正在回答的转圈;「显示另外 N 个」", async () => {
    const shell = await import("../src/renderer/shell/index")
    const { EngineSyncProvider } = await import("../src/renderer/stores/engine-sync")
    const { createComponent } = solid
    ;(window as unknown as { api: Record<string, unknown> }).api = { ...((window as unknown as { api?: Record<string, unknown> }).api ?? {}), workspaceDefaultDir: async () => "/Users/me/code-puppy" }
    const now = Date.now()
    const at = (minutes: number) => now - minutes * 60_000
    const many = Array.from({ length: 8 }, (_, index) => ({ ...session(`p${index}`, `第 ${index + 1} 个`, "/work/app"), updated: at(12 + index) }))
    const listed = [project("/work/app", many), project("/Users/me/code-puppy", [{ ...session("c1", "周末旅行计划", "/Users/me/code-puppy"), updated: at(30) }])]
    const fake = fakeProjects(listed)
    const opened: string[] = []
    const [active, setActive] = createSignal<string | undefined>()
    const sync = { start() {}, session: { status: (id: string) => (id === "p1" ? { type: "busy" } : undefined) } }
    mount(() =>
      createComponent(EngineSyncProvider, {
        sync: sync as never,
        get children() {
          return shell.ChatSidebar({ projects: fake.api, activeSessionId: active, onOpenSession: () => {}, onNewChat: () => {}, onOpenProject: () => opened.push("project"), onSearch: () => {} })
        },
      }),
    )
    await flush(10)
    const head = host.querySelector(".cs-h")!
    expect(text(head.querySelector("b"))).toBe("Code Puppy")
    expect(head.querySelector("svg.mark[data-component='logo-mark']")).not.toBeNull()
    expect(head.querySelector("[aria-label='新建对话']")).not.toBeNull()
    expect([...host.querySelectorAll("section")].map((section) => section.getAttribute("aria-label"))).toEqual(["项目", "app", "Code Puppy"])
    click(host.querySelector("[aria-label='添加项目']"))
    expect(opened).toEqual(["project"])

    const rows = () => [...host.querySelectorAll("section[aria-label='app'] .cs-item")].map((item) => [text(item.querySelector(".lbl")), text(item.querySelector(".meta"))])
    expect(rows()).toEqual([["第 1 个", "12 分钟"], ["第 2 个", ""], ["第 3 个", "14 分钟"], ["第 4 个", "15 分钟"], ["第 5 个", "16 分钟"], ["显示另外 3 个", ""]])
    expect(host.querySelector("section[aria-label='app'] [data-session-running]")!.getAttribute("aria-label")).toBe("正在回答")
    const puppy = [...host.querySelectorAll("section[aria-label='Code Puppy'] .cs-item")].map((item) => [text(item.querySelector(".lbl")), text(item.querySelector(".meta")), item.classList.contains("sub")])
    expect(puppy).toEqual([["周末旅行计划", "30 分钟", true]])
    // ⌘K「对话」一组:行下的小字是它所在的项目,同一个名字。
    expect(shell.sessionItems(listed as never, () => {}).find((item) => item.label === "周末旅行计划")?.sub).toBe("Code Puppy")

    // 打开收在里面的那个:整组展开,那一行看得见。
    setActive("p7")
    await flush(10)
    expect(rows().map((row) => row[0])).toEqual(["第 1 个", "第 2 个", "第 3 个", "第 4 个", "第 5 个", "第 6 个", "第 7 个", "第 8 个"])
  })

  test("#2000 多久以前:刚刚 / 分钟 / 小时 / 昨天 / 天 / 月-日 / 跨年", async () => {
    const { sessionAge } = await import("../src/renderer/shell/chat-sidebar")
    const now = new Date(2026, 11, 4, 15, 0).getTime()
    expect(
      [new Date(2026, 11, 4, 14, 59, 30), new Date(2026, 11, 4, 14, 48), new Date(2026, 11, 4, 13, 0), new Date(2026, 11, 3, 23, 0), new Date(2026, 11, 1, 9, 0), new Date(2026, 10, 30, 9, 0), new Date(2026, 10, 28, 9, 0), new Date(2025, 11, 30, 9, 0)].map((date) =>
        sessionAge(date.getTime(), now),
      ),
    ).toEqual(["刚刚", "12 分钟", "2 小时", "昨天", "3 天", "11-30", "11-28", "2025-12-30"])
  })
})

describe("左栏宽度(#1927)", () => {
  test("拖分隔条实时改根上的 --ui-sidebar-w,松手才写 codepuppy.sidebar.width;键盘每步 16;四个模式共用;收起时为 0 且没有分隔条", async () => {
    ;(window as unknown as { api: unknown }).api = {
      automations: NO_AUTOMATIONS,
      auth: { subscribe: () => () => {}, getState: async () => ({ signedIn: false }) },
      settings: { read: async () => ({ ok: true, value: CODEPUPPY_SETTINGS_DEFAULTS, revision: "0" }) },
      ext: { listInstalls: async () => ({ global: [], project: [] }) },
      activity: { snapshot: async () => ({ revision: 0, items: [] }), onUpdate: () => () => {}, cancel: async () => ({ ok: true }) },
    }
    const sidebarState = await import("../src/renderer/sidebar/sidebar-state")
    localStorage.removeItem("codepuppy.sidebar.width")
    sidebarState.setSidebarWidth(248)
    sidebarState.setSidebarCollapsed(false)
    const { CommandProvider } = await import("../src/renderer/stores/commands")
    const { ThemeProvider } = await import("../src/renderer/stores/theme")
    const shell = await import("../src/renderer/shell/index")
    const projects = { store: { projects: [], ready: true, error: false }, reload: async () => {} } as never
    mount(() =>
      CommandProvider({
        mac: true,
        get children() {
          return ThemeProvider({
            defaultThemeId: "codepuppy",
            get children() {
              return shell.AppShell({
                projects,
                server: () => undefined,
                directory: () => "/work/app",
                chat: () => "对话正文",
                onOpenSession: () => {},
                onNewChat: () => {},
                onOpenProject: () => {},
                railApi: { login() {}, logout() {}, openLink() {}, checkUpdates() {}, installUpdate() {}, subscribeUpdater: () => () => {} },
              })
            },
          })
        },
      }),
    )
    await flush(5)
    const root = () => host.querySelector<HTMLElement>(".ui-app-shell")!
    const width = () => root().style.getPropertyValue("--ui-sidebar-w")
    const sep = () => host.querySelector<HTMLElement>(".ui-app-shell [role='separator'][aria-label='调整左栏宽度']")
    try {
      expect(width()).toBe("248px")
      expect(sep()!.getAttribute("aria-valuemin")).toBe("200")
      expect(sep()!.getAttribute("aria-valuemax")).toBe(String(Math.max(200, window.innerWidth - 48 - 480)))

      sep()!.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, cancelable: true, clientX: 248 }))
      window.dispatchEvent(new PointerEvent("pointermove", { clientX: 300 }))
      await flush()
      expect(width()).toBe("300px")
      expect(localStorage.getItem("codepuppy.sidebar.width")).toBeNull()
      window.dispatchEvent(new PointerEvent("pointerup", { clientX: 300 }))
      await flush()
      expect(localStorage.getItem("codepuppy.sidebar.width")).toBe("300")

      key(sep(), "ArrowRight")
      await flush()
      expect(width()).toBe("316px")
      expect(localStorage.getItem("codepuppy.sidebar.width")).toBe("316")

      click(host.querySelector(`.rail [aria-label="设置"]`))
      await flush(5)
      expect(width()).toBe("316px")
      expect(sep()).not.toBeNull()

      sidebarState.setSidebarCollapsed(true)
      await flush()
      expect(width()).toBe("0px")
      expect(sep()).toBeNull()
    } finally {
      sidebarState.setSidebarCollapsed(false)
      sidebarState.setSidebarWidth(248)
      localStorage.removeItem("codepuppy.sidebar.width")
    }
  })
})

// owner 0.3.5 实机(窗口约 680 宽,左栏与右栏都开着):对话列被挤到约 100px,字一行一两个。
// 对话列要留够最小宽度(480):窗口变窄时先把右栏收起来,还不够再收左栏;窗口变宽它们自己回来。收起是临时的 ——
// 用户的左栏偏好不改写;用户自己点开的那一栏照开,另一栏让位。
describe("窄窗口里对话列留够宽度", () => {
  const resize = async (width: number) => {
    Object.defineProperty(window, "innerWidth", { value: width, configurable: true })
    window.dispatchEvent(new Event("resize"))
    await flush(5)
  }
  /** 生产外壳(对话模式,左栏 248 开着,右栏收着),挂在路由里(定制中心要它),从 1440 宽起步;返回读布局的几样东西与收尾。 */
  async function mountWide() {
    // 四个模式都要挂得上:没列出的窗口能力给「空回答」(与「单一顶栏」那条同一做法)。
    const permissive = (name: string): unknown =>
      new Proxy(function () {}, {
        get: (_target, prop) => (prop === "then" ? undefined : permissive(String(prop))),
        apply: () => (/^(subscribe|on[A-Z])/.test(name) ? () => {} : Promise.resolve(undefined)),
      })
    const stub = (explicit: Record<string, unknown>): unknown =>
      new Proxy(explicit, {
        get: (target, prop) => {
          const value = target[String(prop)]
          if (value === undefined) return prop === "then" ? undefined : permissive(String(prop))
          return value && typeof value === "object" && !Array.isArray(value) ? stub(value as Record<string, unknown>) : value
        },
      })
    ;(window as unknown as { api: unknown }).api = stub({
      automations: NO_AUTOMATIONS,
      auth: { subscribe: () => () => {}, getState: async () => ({ signedIn: false }) },
      settings: { read: async () => ({ ok: true, value: CODEPUPPY_SETTINGS_DEFAULTS, revision: "0" }) },
      ext: { listInstalls: async () => ({ global: [], project: [] }) },
      activity: { snapshot: async () => ({ revision: 0, items: [] }), onUpdate: () => () => {}, cancel: async () => ({ ok: true }) },
    })
    const startWidth = window.innerWidth
    await resize(1440)
    const sidebarState = await import("../src/renderer/sidebar/sidebar-state")
    const rightPanel = await import("../src/renderer/codepuppy-ui/session-workspace/right-panel-state")
    localStorage.removeItem("codepuppy.sidebar.width")
    sidebarState.setSidebarWidth(248)
    sidebarState.setSidebarCollapsed(false)
    rightPanel.setRightPanelOpen(false)
    const { CommandProvider } = await import("../src/renderer/stores/commands")
    const { ThemeProvider } = await import("../src/renderer/stores/theme")
    const shell = await import("../src/renderer/shell/index")
    shell.setShellMode("chat")
    const projects = { store: { projects: [], ready: true, error: false }, reload: async () => {} } as never
    const { MemoryRouter, Route } = await import("@solidjs/router")
    const view = () =>
      CommandProvider({
        mac: true,
        get children() {
          return ThemeProvider({
            defaultThemeId: "codepuppy",
            get children() {
              return shell.AppShell({
                projects,
                server: () => undefined,
                directory: () => "/work/app",
                chat: () => "对话正文",
                onOpenSession: () => {},
                onNewChat: () => {},
                onOpenProject: () => {},
                railApi: { login() {}, logout() {}, openLink() {}, checkUpdates() {}, installUpdate() {}, subscribeUpdater: () => () => {} },
              })
            },
          })
        },
      })
    mount(() => MemoryRouter({ get children() { return Route({ path: "*", component: view }) } }))
    await flush(5)
    const sidebar = () => host.querySelector<HTMLElement>(".ui-app-shell")!.style.getPropertyValue("--ui-sidebar-w")
    const railToggle = () => host.querySelector<HTMLButtonElement>(".tb-right [data-codepuppy-right-rail-toggle]")!
    const layout = () => ({ sidebar: sidebar(), rail: railToggle().getAttribute("aria-expanded") })
    const toggleRail = async () => {
      click(railToggle())
      await flush(5)
    }
    /** ⌘B:用户亲手开合左栏(菜单与 ⌘K 走同一条命令)。 */
    const toggleSidebarByHand = async () => {
      document.dispatchEvent(new KeyboardEvent("keydown", { key: "b", metaKey: true, bubbles: true, cancelable: true }))
      await flush(5)
    }
    /** 定制中心主区页头的分类页签(左栏收起时才有,作为第二套入口)。 */
    const hubTabs = () => host.querySelector(".codepuppy-ext-tabs")
    const restore = async () => {
      shell.setShellMode("chat")
      await resize(startWidth)
      sidebarState.setSidebarCollapsed(false)
      sidebarState.setSidebarWidth(248)
      rightPanel.setRightPanelOpen(false)
      localStorage.removeItem("codepuppy.sidebar.width")
      localStorage.removeItem("codepuppy.sidebar.collapsed")
    }
    return { shell, sidebarState, rightPanel, sidebar, layout, toggleRail, toggleSidebarByHand, hubTabs, restore }
  }

  test("变窄先收右栏、再收左栏,变宽都回来;窄窗口里点开哪栏就开哪栏、另一栏让位;不改写左栏偏好", async () => {
    const { sidebarState, layout, toggleRail, restore } = await mountWide()
    try {
      await toggleRail()
      expect(layout(), "宽窗口:左栏与右栏都开着").toEqual({ sidebar: "248px", rail: "true" })

      // 1000 宽:左栏 248 + 右栏 320 之后对话列不到 480 —— 先收右栏,左栏留着。
      await resize(1000)
      expect(layout()).toEqual({ sidebar: "248px", rail: "false" })
      // 680 宽:再收左栏。
      await resize(680)
      expect(layout()).toEqual({ sidebar: "0px", rail: "false" })
      expect(localStorage.getItem("codepuppy.sidebar.collapsed"), "左栏偏好不被改写").toBe("0")

      // 变宽:左栏先回来,够宽右栏也回来(用户没关过它)。
      await resize(1000)
      expect(layout()).toEqual({ sidebar: "248px", rail: "false" })
      await resize(1440)
      expect(layout()).toEqual({ sidebar: "248px", rail: "true" })

      // 1000 宽窗口里亲手点开右栏:右栏开,左栏让位;关上右栏,左栏回来。
      await resize(1000)
      expect(layout()).toEqual({ sidebar: "248px", rail: "false" })
      await toggleRail()
      expect(layout()).toEqual({ sidebar: "0px", rail: "true" })
      await toggleRail()
      expect(layout()).toEqual({ sidebar: "248px", rail: "false" })

      // 680 宽窗口里亲手打开左栏:左栏开(右栏开着就让位)。
      await toggleRail()
      await resize(680)
      expect(layout()).toEqual({ sidebar: "0px", rail: "false" })
      sidebarState.toggleSidebar()
      await flush(5)
      expect(layout()).toEqual({ sidebar: "200px", rail: "false" })
    } finally {
      await restore()
    }
  })

  test("最近一次亲手的操作说了算:1000 宽里开着右栏时按 ⌘B 打开左栏,右栏让位;再亲手开右栏,左栏让位;变宽两栏都回来", async () => {
    const { layout, toggleRail, toggleSidebarByHand, restore } = await mountWide()
    try {
      await resize(1000)
      await toggleRail()
      expect(layout(), "亲手开右栏:左栏让位").toEqual({ sidebar: "0px", rail: "true" })
      await toggleSidebarByHand()
      expect(layout(), "亲手开左栏:右栏让位,对话列不被挤到 480 以下").toEqual({ sidebar: "248px", rail: "false" })
      await toggleRail()
      expect(layout(), "再亲手开右栏:左栏让位").toEqual({ sidebar: "0px", rail: "true" })
      await toggleSidebarByHand()
      expect(layout()).toEqual({ sidebar: "248px", rail: "false" })
      await resize(1440)
      expect(layout(), "两栏都放得下:都在").toEqual({ sidebar: "248px", rail: "true" })
    } finally {
      await restore()
    }
  })

  test("亲手开的右栏:变宽有地方左栏就回来,变宽不会把它收掉;切去设置再回来它还开着;设置与定制中心的左栏不被收,定制中心不出第二套分类页签", async () => {
    const { shell, rightPanel, sidebar, layout, toggleRail, hubTabs, restore } = await mountWide()
    try {
      // 1000 宽亲手开右栏,左栏让位;拉到 1440 两栏都放得下:左栏回来,右栏还开着。
      await resize(1000)
      await toggleRail()
      expect(layout()).toEqual({ sidebar: "0px", rail: "true" })
      await resize(1440)
      expect(layout()).toEqual({ sidebar: "248px", rail: "true" })

      // 680 宽亲手开右栏;拉到 760 —— 地方变大了,右栏不收;两栏还放不下,左栏继续让位。
      await toggleRail()
      await resize(680)
      await toggleRail()
      expect(layout()).toEqual({ sidebar: "0px", rail: "true" })
      await resize(760)
      expect(layout()).toEqual({ sidebar: "0px", rail: "true" })

      // 1000 宽开着右栏切去设置:设置的左栏照常在;回到对话,右栏还开着,左栏照旧让位。
      await resize(1000)
      expect(layout()).toEqual({ sidebar: "0px", rail: "true" })
      shell.setShellMode("settings")
      await flush(5)
      expect(sidebar()).toBe("248px")
      shell.setShellMode("chat")
      await flush(5)
      expect(layout()).toEqual({ sidebar: "0px", rail: "true" })

      // 停在定制中心时,对话那边要求打开右栏(例如连接器视图):定制中心的左栏不收,主区也不因此多出一套分类页签;
      // 回到对话,右栏开着、左栏让位。
      await toggleRail()
      expect(layout()).toEqual({ sidebar: "248px", rail: "false" })
      shell.setShellMode("extensions")
      await flush(10)
      expect(hubTabs(), "左栏开着时分类只在左栏").toBeNull()
      rightPanel.setRightPanelOpen(true)
      await flush(5)
      expect(sidebar()).toBe("248px")
      expect(hubTabs(), "左栏开着时分类只在左栏").toBeNull()
      shell.setShellMode("chat")
      await flush(5)
      expect(layout()).toEqual({ sidebar: "0px", rail: "true" })
    } finally {
      await restore()
    }
  })
})

describe("单一顶栏与顶栏右侧", () => {
  test("会话面包屑进外框唯一顶栏;右栏开关在对话模式;问题与后台活动四个模式都在;归档项目里的来源会话照样打开", async () => {
    const item = { id: "a1", kind: "cloud-job", title: "生成报告", status: "running", origin: { directory: "/archived/app", sessionID: "s_archived" }, cancellable: false, startedAt: Date.now(), updatedAt: Date.now() }
    // 四个模式都要挂得上:没列出的窗口能力给「空回答」(与上面定制中心那条同一做法)。
    const permissive = (name: string): unknown =>
      new Proxy(function () {}, {
        get: (_target, prop) => (prop === "then" ? undefined : permissive(String(prop))),
        apply: () => (/^(subscribe|on[A-Z])/.test(name) ? () => {} : Promise.resolve(undefined)),
      })
    const stub = (explicit: Record<string, unknown>): unknown =>
      new Proxy(explicit, {
        get: (target, prop) => {
          const value = target[String(prop)]
          if (value === undefined) return prop === "then" ? undefined : permissive(String(prop))
          return value && typeof value === "object" && !Array.isArray(value) ? stub(value as Record<string, unknown>) : value
        },
      })
    ;(window as unknown as { api: unknown }).api = stub({
      auth: { subscribe: () => () => {}, getState: async () => ({ status: "logged-out", mode: "byok" }) },
      settings: { read: async () => ({ ok: true, value: CODEPUPPY_SETTINGS_DEFAULTS, revision: "0" }) },
      ext: { listInstalls: async () => ({ global: [], project: [] }) },
      activity: { snapshot: async () => ({ revision: 1, items: [item] }), onUpdate: () => () => {}, cancel: async () => ({ ok: true }) },
      automations: {
        // 一条上次失败、一条好好的:窄轨「自动化」上只数失败的那条。
        list: async () => ({
          tasks: [
            { ...SHELL_TASK, id: "t_fail", name: "月度账单对账", lastRun: { at: "2026-12-01T02:00:00", status: "failed" } },
            { ...SHELL_TASK, id: "t_ok", name: "每日站会摘要", lastRun: { at: "2026-12-01T09:00:00", status: "ok" } },
          ],
          state: { pausedAll: false },
          loginItem: false,
        }),
        onEvent: () => () => {},
        loginItem: async () => ({ openAtLogin: false }),
        cloudSync: async () => ({ schedules: [], pulled: { pulled: 0 } }),
      },
    })
    const { MemoryRouter, Route } = await import("@solidjs/router")
    const { CommandProvider } = await import("../src/renderer/stores/commands")
    const { ThemeProvider } = await import("../src/renderer/stores/theme")
    const shell = await import("../src/renderer/shell/index")
    const workspace = await import("../src/renderer/codepuppy-ui/session-workspace/session-workspace-test-runtime")
    const rightPanel = await import("../src/renderer/codepuppy-ui/session-workspace/right-panel-state")
    const problems = await import("../src/renderer/codepuppy-ui/problems")
    rightPanel.setRightPanelOpen(false)
    const opened: Array<{ id: string; directory: string }> = []
    shell.setShellMode("chat")
    const projects = { store: { projects: [], ready: true, error: false }, reload: async () => {} } as never
    const view = () =>
      CommandProvider({
        mac: true,
        get children() {
          return ThemeProvider({
            defaultThemeId: "codepuppy",
            get children() {
              return shell.AppShell({
                projects,
                // #1951:来源会话不在左栏清单里时,先问用户在浏览的那台引擎有没有它 —— 有才按它打开。
                server: (() => ({ client: { session: { get: async (id: string) => ({ id, directory: "/archived/app" }) } } })) as never,
                directory: () => "/tmp/workspace",
                activeSessionId: () => "ses_idle",
                chat: () => workspace.SessionWorkspaceHarness(),
                onOpenSession: (session) => opened.push({ id: session.id, directory: session.directory }),
                onOpenAutomationSession: async () => {
                  throw new Error("主引擎有这个会话时不该去问自动化引擎")
                },
                onNewChat: () => {
                  throw new Error("有来源会话时不该开新对话")
                },
                onOpenProject: () => {},
                railApi: { login() {}, logout() {}, openLink() {}, checkUpdates() {}, installUpdate() {}, subscribeUpdater: () => () => {} },
              })
            },
          })
        },
      })
    mount(() => MemoryRouter({ get children() { return Route({ path: "*", component: view }) } }))
    await flush(10)
    // 单一顶栏(#574):全窗只有外框的一个 header,会话面包屑在它的标题位里,工作区不再自带顶栏。
    expect(document.querySelectorAll("header")).toHaveLength(1)
    expect(host.querySelector(".tb .tb-title [data-codepuppy-session-workspace-topbar]")).not.toBeNull()
    expect(text(host.querySelector(".tb-title"))).toContain("整理架构说明")
    expect(host.querySelector(".a-swk-topbar")).toBeNull()

    // 右栏开关在顶栏右侧,读写全应用唯一的开合。
    const toggle = () => host.querySelector<HTMLButtonElement>(".tb-right [data-codepuppy-right-rail-toggle]")
    expect(toggle()!.getAttribute("aria-expanded")).toBe("false")
    expect(host.querySelector("[data-codepuppy-session-rail-host]")).toBeNull()
    click(toggle())
    await flush(5)
    expect(rightPanel.rightPanelOpen()).toBe(true)
    expect(toggle()!.getAttribute("aria-expanded")).toBe("true")
    expect(host.querySelector("[data-codepuppy-session-rail-host]")).not.toBeNull()
    rightPanel.setRightPanelOpen(false)

    // 窄轨(#shell-chat):对话 / 定制中心 / 自动化在上,设置在底部头像上方;「自动化」上的红色个数 = 上次运行失败的任务数,
    // 不用先进自动化页。
    const rail = host.querySelector(".rail")!
    const railOrder = [...rail.children].map((node) => (node.classList.contains("rail-grow") ? "—" : (node.querySelector("[aria-label]") ?? node).getAttribute("aria-label")))
    expect(railOrder.slice(0, 5)).toEqual(["对话", "定制中心", "自动化", "—", "设置"])
    expect(railOrder.length, "设置下面应该紧跟头像菜单").toBe(6)
    expect(text(rail.querySelector('[aria-label="自动化"] .ui-badge'))).toBe("1")
    expect(rail.querySelector('[aria-label="对话"] .ui-badge')).toBeNull()

    // 问题与后台活动:四个模式都在;会话菜单与右栏开关只在对话模式。「问题 N」是警示色徽标(#topbar-activity)。
    problems.putProblem({ key: "p1", title: "连接器断开", attention: true })
    await flush(5)
    const problemsTrigger = host.querySelector(".tb-right [aria-label='1 个未恢复问题']")!
    expect([...problemsTrigger.classList]).toEqual(expect.arrayContaining(["ui-badge", "warning"]))
    expect(problemsTrigger.classList.contains("ui-btn")).toBe(false)
    for (const mode of ["extensions", "automations", "settings", "chat"] as const) {
      shell.setShellMode(mode)
      await flush(20)
      expect(host.querySelector(".tb-right .cp-activity__trigger")).not.toBeNull()
      expect(text(host.querySelector(".tb-right"))).toContain("问题 1")
      expect(toggle() === null).toBe(mode !== "chat")
    }

    // #2000 样张 #shell-settings:设置左栏四组;诊断与恢复带未恢复问题数;「←」回到进设置之前的模式。
    shell.setShellMode("automations")
    await flush(5)
    shell.setShellMode("settings")
    await flush(10)
    const side = host.querySelector("aside.cs")!
    expect([...side.querySelectorAll(".cs-sec")].map(text)).toEqual(["通用", "账户", "安全", "数据"])
    // 同一样张的左栏:数据组第一项叫「存储与记忆」;「自动批准权限」已在常规里,安全组不再单列一个只有它的「运行权限」。
    expect([...side.querySelectorAll(".cs-item .lbl")].map(text)).toEqual([
      "常规", "外观", "通知", "快捷键", "账户与用量", "模型与服务商", "工具与网络", "存储与记忆", "运行环境", "诊断与恢复",
    ])
    const diagnostics = [...side.querySelectorAll(".cs-item")].find((row) => text(row.querySelector(".lbl")) === "诊断与恢复")!
    expect(text(diagnostics.querySelector("[data-settings-problems]"))).toBe("1")
    click(side.querySelector('[aria-label="返回"]'))
    await flush(5)
    expect(shell.shellMode()).toBe("automations")
    // 「显示或隐藏右栏」(默认 ⌘⇧B):对话里开合右栏;别的模式下不动它。
    const railKey = () => document.dispatchEvent(new KeyboardEvent("keydown", { key: "B", metaKey: true, shiftKey: true, bubbles: true, cancelable: true }))
    railKey()
    await flush(5)
    expect(rightPanel.rightPanelOpen()).toBe(false)
    shell.setShellMode("chat")
    await flush(5)
    railKey()
    await flush(5)
    expect(rightPanel.rightPanelOpen()).toBe(true)
    rightPanel.setRightPanelOpen(false)

    // 「回到对话」:来源会话不在侧栏清单里(归档项目)也直接打开它,不退回开新对话。
    shell.setShellMode("settings")
    await flush(5)
    click(host.querySelector(".tb-right .cp-activity__trigger"))
    await flush(10)
    click(document.querySelector('[aria-label="回到对话"]'))
    await flush(5)
    expect(opened).toEqual([{ id: "s_archived", directory: "/archived/app" }])
    expect(shell.shellMode()).toBe("chat")
    problems.forgetProblem("p1")
  })
})

// DESIGN-v033-plugins-preview-office §4.9(`#1951`):活动条目的来源只有目录与会话 id,没有服务器。不在左栏清单里的会话:
// 用户在浏览的引擎有它 ⇒ 按它打开(上一组);没有、而后台自动化引擎有 ⇒ 经自动化会话的打开方式;两边都没有 ⇒ 在来源目录开新对话。
describe("活动胶囊「回到对话」按会话所在的引擎打开(#1951)", () => {
  async function mountOrigin(input: { primaryHas: boolean; automationHas: boolean }) {
    const item = { id: "a2", kind: "cloud-job", title: "整理周报", status: "running", origin: { directory: "/repo/app", sessionID: "ses_auto" }, cancellable: false, startedAt: Date.now(), updatedAt: Date.now() }
    const permissive = (name: string): unknown =>
      new Proxy(function () {}, {
        get: (_target, prop) => (prop === "then" ? undefined : permissive(String(prop))),
        apply: () => (/^(subscribe|on[A-Z])/.test(name) ? () => {} : Promise.resolve(undefined)),
      })
    const stub = (explicit: Record<string, unknown>): unknown =>
      new Proxy(explicit, {
        get: (target, prop) => {
          const value = target[String(prop)]
          if (value === undefined) return prop === "then" ? undefined : permissive(String(prop))
          return value && typeof value === "object" && !Array.isArray(value) ? stub(value as Record<string, unknown>) : value
        },
      })
    ;(window as unknown as { api: unknown }).api = stub({
      auth: { subscribe: () => () => {}, getState: async () => ({ status: "logged-out", mode: "byok" }) },
      settings: { read: async () => ({ ok: true, value: CODEPUPPY_SETTINGS_DEFAULTS, revision: "0" }) },
      ext: { listInstalls: async () => ({ global: [], project: [] }) },
      activity: { snapshot: async () => ({ revision: 1, items: [item] }), onUpdate: () => () => {}, cancel: async () => ({ ok: true }) },
    })
    const { MemoryRouter, Route } = await import("@solidjs/router")
    const { CommandProvider } = await import("../src/renderer/stores/commands")
    const { ThemeProvider } = await import("../src/renderer/stores/theme")
    const shell = await import("../src/renderer/shell/index")
    const calls = { opened: [] as string[], automation: [] as string[], newChat: [] as Array<string | undefined>, primaryAsked: [] as string[] }
    shell.setShellMode("settings")
    const projects = { store: { projects: [], ready: true, error: false }, reload: async () => {} } as never
    const server = () => ({
      client: {
        session: {
          get: async (id: string) => {
            calls.primaryAsked.push(id)
            if (!input.primaryHas) throw new Error("not found")
            return { id, directory: "/repo/app" }
          },
        },
      },
    })
    const view = () =>
      CommandProvider({
        mac: true,
        get children() {
          return ThemeProvider({
            defaultThemeId: "codepuppy",
            get children() {
              return shell.AppShell({
                projects,
                server: server as never,
                directory: () => "/tmp/workspace",
                activeSessionId: () => undefined,
                chat: () => null as never,
                onOpenSession: (session) => void calls.opened.push(session.id),
                onOpenAutomationSession: async (sessionID: string) => (calls.automation.push(sessionID), input.automationHas),
                onNewChat: (directory) => void calls.newChat.push(directory),
                onOpenProject: () => {},
                railApi: { login() {}, logout() {}, openLink() {}, checkUpdates() {}, installUpdate() {}, subscribeUpdater: () => () => {} },
              })
            },
          })
        },
      })
    mount(() => MemoryRouter({ get children() { return Route({ path: "*", component: view }) } }))
    await flush(10)
    click(host.querySelector(".tb-right .cp-activity__trigger"))
    await flush(10)
    click(document.querySelector('[aria-label="回到对话"]'))
    await flush(10)
    return { calls, mode: () => shell.shellMode() }
  }

  test("主引擎没有、后台自动化引擎有 ⇒ 经自动化会话的打开方式打开,不拼到主引擎地址上,也不开新对话", async () => {
    const { calls, mode } = await mountOrigin({ primaryHas: false, automationHas: true })
    expect(calls).toEqual({ opened: [], automation: ["ses_auto"], newChat: [], primaryAsked: ["ses_auto"] })
    expect(mode()).toBe("chat")
  })

  test("两边都没有 ⇒ 在来源目录开新对话", async () => {
    const { calls } = await mountOrigin({ primaryHas: false, automationHas: false })
    expect(calls).toEqual({ opened: [], automation: ["ses_auto"], newChat: ["/repo/app"], primaryAsked: ["ses_auto"] })
  })
})

// REQ-147(ac#1207)更新状态条:旧账户浮层随旧侧栏删除,呈现落在窄栏的 `UpdaterPill`,「检查更新」在头像菜单里。
describe("窄栏更新状态条(REQ-147)", () => {
  const VERSION_SENTINEL = "9.9.7-ac1207-sentinel"
  const MESSAGE_SENTINEL = "boom-ac1207-sentinel"
  type UpdaterState = import("../src/shared/updater-types").UpdaterState

  async function mountShell(initial?: UpdaterState, api: Record<string, unknown> = {}) {
    const calls = { check: 0, install: 0 }
    let push: ((state: UpdaterState) => void) | undefined
    ;(window as unknown as { api: unknown }).api = {
      automations: NO_AUTOMATIONS,
      auth: { subscribe: () => () => {}, getState: async () => ({ status: "logged-out", mode: "byok" }) },
      activity: { snapshot: async () => ({ revision: 0, items: [] }), onUpdate: () => () => {}, cancel: async () => ({ ok: true }) },
      ...api,
    }
    const { CommandProvider, useCommand } = await import("../src/renderer/stores/commands")
    const { ThemeProvider } = await import("../src/renderer/stores/theme")
    const shell = await import("../src/renderer/shell/index")
    shell.setShellMode("chat")
    const projects = { store: { projects: [], ready: true, error: false }, reload: async () => {} } as never
    let commands: ReturnType<typeof useCommand> | undefined
    mount(() =>
      CommandProvider({
        mac: true,
        get children() {
          commands = useCommand()
          return ThemeProvider({
            defaultThemeId: "codepuppy",
            get children() {
              return shell.AppShell({
                projects,
                server: () => undefined,
                directory: () => undefined,
                chat: () => document.createElement("div"),
                onOpenSession: () => {},
                onNewChat: () => {},
                onOpenProject: () => {},
                railApi: {
                  login() {},
                  logout() {},
                  openLink() {},
                  checkUpdates: () => void calls.check++,
                  installUpdate: () => void calls.install++,
                  subscribeUpdater: (cb) => {
                    push = cb
                    if (initial) cb(initial)
                    return () => {}
                  },
                },
              })
            },
          })
        },
      }),
    )
    await flush(5)
    return {
      calls,
      /** 系统菜单的命令经 MenuCommandBridge 进来,就是 trigger(id, "menu")。 */
      menu: async (id: string) => {
        commands!.trigger(id, "menu")
        await flush(5)
      },
      push: async (state: UpdaterState) => {
        expect(push, "窄栏应已订阅更新状态").toBeDefined()
        push!(state)
        await flush(5)
      },
    }
  }
  const pill = () => document.querySelector(".ui-updater-pill")

  test("AC1:头像菜单点「检查更新」后,五个状态各有可见文案且互不相同(版本号逐字出现,失败不露原话)", async () => {
    const shell = await mountShell()
    expect(pill(), "初始(disabled)不画更新条").toBeNull()
    const trigger = host.querySelector('.rail [aria-label="账户与偏好"]') ?? host.querySelector(".rail-btn[aria-haspopup]")
    expect(trigger, "窄栏头像菜单未挂载").not.toBeNull()
    trigger!.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, button: 0, pointerType: "mouse" }))
    click(trigger)
    await flush(10)
    const item = [...document.querySelectorAll(".ui-acct-pop button")].find((node) => text(node).startsWith("检查更新"))
    expect(item, "头像弹层里没有「检查更新」").toBeDefined()
    click(item)
    await flush(10)
    expect(shell.calls.check).toBe(1)

    const states: UpdaterState[] = [
      { status: "checking" },
      { status: "downloading", version: VERSION_SENTINEL },
      { status: "ready", version: VERSION_SENTINEL },
      { status: "up-to-date" },
      { status: "error", message: MESSAGE_SENTINEL },
    ]
    const copies: string[] = []
    for (const state of states) {
      await shell.push(state)
      const el = pill()
      expect(el, `status=${state.status} 应有可见呈现`).not.toBeNull()
      expect(el!.getAttribute("data-status")).toBe(state.status)
      const copy = text(el)
      expect(copy.length).toBeGreaterThan(0)
      expect(copy.includes("codepuppy.updater."), `裸 i18n key:${copy}`).toBe(false)
      copies.push(copy)
    }
    expect(new Set(copies).size, copies.join(" | ")).toBe(states.length)
    expect(copies[1]).toContain(VERSION_SENTINEL)
    expect(copies[2]).toContain(VERSION_SENTINEL)
    // UX-10:失败只写人话,下载器的原话不上条。
    expect(copies[4]).not.toContain(MESSAGE_SENTINEL)
  })

  test("AC2:订阅回放 ready(重启恢复投影)→ 零交互即可见安装入口,点它调 install", async () => {
    const shell = await mountShell({ status: "ready", version: VERSION_SENTINEL })
    const el = pill()
    expect(el, "ready 回放后更新条直接可见").not.toBeNull()
    expect(text(el)).toContain(VERSION_SENTINEL)
    const install = [...el!.querySelectorAll("button")].find((button) => !button.getAttribute("aria-label"))
    expect(install, "ready 态应有安装按钮").toBeDefined()
    click(install)
    await flush(5)
    expect(shell.calls.install).toBe(1)
  })

  test("反例:未主动检查时 up-to-date 不显示(可见性由映射门控,不是常亮)", async () => {
    await mountShell({ status: "up-to-date" })
    expect(pill()).toBeNull()
  })

  // UX-10:过去系统菜单「检查更新」弹的是系统英文对话框(No Updates / Update Ready);头像菜单点过一次之后,
  // 「主动检查过」永远为真,后台每十分钟一次的检查结果也冒出来。
  test("UX-10 系统菜单「检查更新」:窗口里的更新条就地给中文结果;之后后台检查的结果不再冒出来", async () => {
    const shell = await mountShell()
    await shell.menu("app.checkForUpdates")
    expect(shell.calls.check, "系统菜单的「检查更新」没交给窗口").toBe(1)
    await shell.push({ status: "checking" })
    expect(text(pill())).toBe("正在检查更新…")
    await shell.push({ status: "up-to-date" })
    expect(text(pill())).toBe("已是最新版本")
    await shell.push({ status: "checking" })
    expect(pill(), "后台检查不该显示").toBeNull()
    await shell.push({ status: "up-to-date" })
    expect(pill(), "后台检查的「已是最新」不该显示").toBeNull()
  })

  // #2000 31c:设置「版本」卡上有「检查更新」(过去只在头像菜单与系统菜单里)。它走同一个检查入口:结果在窗口的更新条里用中文就地给出。
  // Red on 6a7c948ce5: the 版本 card had no 「检查更新」.
  test("#2000 31c 设置「版本」卡点「检查更新」:与头像菜单同一个检查,结果就地用中文给出", async () => {
    const shell = await mountShell(undefined, {
      settings: { read: async () => ({ ok: true, value: CODEPUPPY_SETTINGS_DEFAULTS, revision: "0" }) },
      runtimes: { status: async () => [], onChange: () => () => {} },
      buildIdentity: async () => ({ version: "0.3.6", channel: "prod", commit: "abc1234", date: "2026-12-09", origin: "release", os: "macOS 15.3", arch: "arm64", engine: "2.2.5" }),
    })
    const { openSettingsSection } = await import("../src/renderer/shell/index")
    openSettingsSection("runtimes")
    await flush(30)
    const card = host.querySelector("[data-version-card]")
    expect(card, "设置里没有「版本」卡").not.toBeNull()
    const check = [...card!.querySelectorAll("button")].find((button) => text(button) === "检查更新")
    expect(check, "「版本」卡上没有「检查更新」").toBeDefined()
    click(check)
    await flush(5)
    expect(shell.calls.check).toBe(1)
    await shell.push({ status: "checking" })
    expect(text(pill())).toBe("正在检查更新…")
    await shell.push({ status: "up-to-date" })
    expect(text(pill())).toBe("已是最新版本")
  })

  // 复审 6:重启恢复的「已就绪」点「重启安装」,main 先重验一次(检查 → 失败或下载)。那次检查是用户点出来的:
  // 「正在检查」与离线失败都要显示,不能当成后台检查藏起来、让按钮点了像没反应。
  test("UX-10 重启恢复的更新点「重启安装」:安装前那次重验的「正在检查」与失败照样显示", async () => {
    const shell = await mountShell({ status: "ready", version: VERSION_SENTINEL })
    const install = [...pill()!.querySelectorAll("button")].find((button) => !button.getAttribute("aria-label"))
    click(install)
    await flush(5)
    expect(shell.calls.install).toBe(1)
    await shell.push({ status: "checking" })
    expect(text(pill()), "安装前的重验应显示「正在检查」").toBe("正在检查更新…")
    await shell.push({ status: "error", message: "网络断开" })
    expect(text(pill()), "重验失败应说出来").toContain("更新没成功")
  })

  // UX-10:失败过去写「检查更新失败：<下载器原话>」(英文 / 网络错误码),也没有再试一次的地方。
  test("UX-10 更新失败:一句人话 + 「重试」;点重试走同一个检查入口,这一条就地变成「正在检查」再给结果", async () => {
    const shell = await mountShell()
    await shell.menu("app.checkForUpdates")
    await shell.push({ status: "checking" })
    await shell.push({ status: "error", message: "net::ERR_INTERNET_DISCONNECTED" })
    const failed = pill()!
    expect(text(failed.querySelector(".ellipsis"))).toBe("更新没成功")
    expect(text(failed)).not.toContain("ERR_INTERNET_DISCONNECTED")
    const retry = [...failed.querySelectorAll("button")].find((button) => text(button) === "重试")
    expect(retry, "失败的更新条上没有「重试」").toBeDefined()
    click(retry)
    await flush(5)
    expect(shell.calls.check, "「重试」没有再检查一次").toBe(2)
    await shell.push({ status: "checking" })
    expect(text(pill()), "重试的那次检查应就地显示").toBe("正在检查更新…")
    await shell.push({ status: "up-to-date" })
    expect(text(pill())).toBe("已是最新版本")
  })

  test("UX-10 检查早已在跑时点「检查更新」:那次的结果照样显示;再往后的后台检查不显示", async () => {
    const shell = await mountShell({ status: "checking" })
    expect(pill()).toBeNull()
    await shell.menu("app.checkForUpdates")
    await shell.push({ status: "error", message: "网络断开" })
    expect(text(pill())).toContain("更新没成功")
    await shell.push({ status: "checking" })
    await shell.push({ status: "error", message: "网络断开" })
    expect(pill()).toBeNull()
  })
})

// #1934(DESIGN-v033-shell-layout-a11y §4.13):头像弹层的账户段与设置「账户与用量」读同一份登录态与同一份账户现值。
// 尚未读到登录态不当未登录;已登录没邮箱写「已登录」;摘要三类分开;登出 / 换号之后不再显示上一个账号的数。
// #2018 B3:弹层改成经典卡片式(身份栏 + 现值卡 + 订阅 / 充值 + 动作行 + 外观三段 + 退出登录 + 版本号),0.3.8 的链路一条不少。
// 反向验证(实测):把弹层的登录态初值改回 `{ status: "logged-out" }` ⇒「尚未读到」转红;去掉 Popover 的打开回调 ⇒
// 「打开弹层就取」转红;「查看套餐 / 充值」不先标记过期 ⇒「回到窗口一定重取」转红。
describe("头像弹层的账户段(#1934 · #2018)", () => {
  type AuthState = import("../src/preload/types").AuthState
  type AccountSummary = import("../src/preload/types").AccountSummary

  const signedIn: AuthState = { status: "logged-in", mode: "platform", platformStatus: "ready", identityEpoch: 1 }
  const loggedOut: AuthState = { status: "logged-out", mode: "byok" }
  const activeSummary: AccountSummary = {
    balanceFen: 128450,
    walletUsedFen: 0,
    plan: { id: "pro", name: "专业版", status: "active", window5h: { usedCredits: 62, limitCredits: 100, resetsInMin: 30 }, window7d: { usedCredits: 38, limitCredits: 100, resetsInMin: 6000 }, renewsAt: "", daysLeft: 3 },
    usage: { todayTokens: 12_345, weekTokens: 0, tasksThisMonth: 0 },
    usageSeries: [],
  }
  const IDENTITY = { version: "0.3.9", channel: "prod", commit: "abc1234", date: "2026-12-15", origin: "release", os: "macOS 15.3", arch: "arm64", engine: "2.2.5" }

  /** main 那一侧:登录态(首读可以先压住,模拟「尚未读到」)、账户摘要、订阅 / 充值页、构建标识。 */
  function accountMain(first: AuthState | undefined, summary: AccountSummary = activeSummary) {
    let current = first
    let push: (state: AuthState) => void = () => {}
    let releaseFirst: ((state: AuthState) => void) | undefined
    const seen = { summary: 0, billing: [] as string[], login: 0, logout: 0, links: [] as string[], checks: 0, schemes: [] as string[], settings: 0 }
    ;(window as unknown as { api: unknown }).api = {
      automations: NO_AUTOMATIONS,
      auth: {
        getState: () => (current ? Promise.resolve(current) : new Promise<AuthState>((resolve) => (releaseFirst = resolve))),
        subscribe: (callback: (state: AuthState) => void) => ((push = callback), () => {}),
        start: async () => {},
      },
      account: { summary: async () => (seen.summary++, summary) },
      cloud: { openBillingPage: async (page: string) => void seen.billing.push(page) },
      buildIdentity: async () => IDENTITY,
    }
    return {
      seen,
      set: async (state: AuthState) => {
        current = state
        releaseFirst?.(state)
        releaseFirst = undefined
        push(state)
        await flush(30)
      },
    }
  }

  async function mountMenu(seen: ReturnType<typeof accountMain>["seen"]) {
    const shell = await import("../src/renderer/shell/index")
    mount(() =>
      shell.RailAccountMenu({
        api: {
          login: () => void seen.login++,
          logout: () => void seen.logout++,
          openLink: (url) => void seen.links.push(url),
          checkUpdates: () => void seen.checks++,
          installUpdate() {},
          subscribeUpdater: () => () => {},
        },
        colorScheme: () => "light",
        setColorScheme: (scheme) => void seen.schemes.push(scheme),
        onOpenSettings: () => void seen.settings++,
      }),
    )
    await flush(30)
    return shell
  }

  // happy-dom 没有动画事件,关上的 Kobalte 弹层可能带 data-closed 留在 DOM 里;只看打开着的那一个。
  const panel = () => document.querySelector(".ui-acct-pop:not([data-closed])")
  const openMenu = async () => {
    const trigger = host.querySelector('[aria-label="账户与偏好"]')
    expect(trigger, "头像弹层未挂载").not.toBeNull()
    trigger!.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, button: 0, pointerType: "mouse" }))
    click(trigger)
    await flush(30)
    expect(panel(), "点头像没有展开弹层").not.toBeNull()
  }
  /** 按钮上写的字:动作行只取名字那一段(「设置」后面的 ⌘, 键帽不算)。 */
  const buttonLabel = (node: Element) => text(node.querySelector(".grow") ?? node)
  /** 弹层里按顺序出现的文字:身份栏(名字、第二行、徽标)、现值卡每行「名称 值」、每个按钮。 */
  const menuLines = () =>
    [...(panel()?.querySelectorAll(".ui-acct-name, .ui-acct-sub, .ui-acct-head .ui-badge, .ui-acct-card dt, button") ?? [])].map((node) =>
      node.tagName === "DT" ? `${text(node)} ${text(node.nextElementSibling)}` : node.tagName === "BUTTON" ? buttonLabel(node) : text(node),
    )
  const buttonOf = (label: string) => [...(panel()?.querySelectorAll("button") ?? [])].find((node) => buttonLabel(node) === label) as HTMLElement | undefined
  const chooseItem = async (label: string) => {
    const item = buttonOf(label)
    expect(item, `弹层里没有「${label}」`).toBeDefined()
    click(item)
    await flush(30)
  }

  beforeEach(() => {
    resetAuthRecoveryForTests()
    accountState.resetAccountSummaryForTests()
  })
  afterEach(() => {
    resetAuthRecoveryForTests()
    accountState.resetAccountSummaryForTests()
  })

  test("尚未读到登录态时写「正在读取账户…」,既不出登录也不出退出;读到未登录后只给「登录 / 注册」", async () => {
    const main = accountMain(undefined)
    await mountMenu(main.seen)
    await openMenu()
    expect(menuLines()).toContain("正在读取账户…")
    for (const absent of ["未登录", "登录 / 注册", "退出登录", "账户与用量"]) expect(menuLines()).not.toContain(absent)

    await main.set(loggedOut)
    expect(menuLines()).toContain("未登录")
    expect(menuLines()).toContain("登录后同步平台额度与云能力")
    expect(menuLines()).toContain("登录 / 注册")
    expect(menuLines()).not.toContain("退出登录")
    expect(menuLines()).not.toContain("账户与用量")
    await chooseItem("登录 / 注册")
    expect(main.seen.login).toBe(1)
    expect(panel(), "点了登录弹层应收起").toBeNull()
  })

  test("已登录没有邮箱:写「已登录」与计费方式;打开弹层就取账户现值,会员徽标、7 天额度、余额、今日用量分开写;「账户与用量」进设置的账户一节", async () => {
    const main = accountMain(signedIn)
    const shell = await mountMenu(main.seen)
    expect(host.querySelector('[role="img"]')?.getAttribute("aria-label")).toBe("已登录")
    expect(text(host.querySelector('[role="img"]'))).toBe("我")
    const reads = main.seen.summary
    await openMenu()
    expect(main.seen.summary).toBe(reads + 1)

    // 弹层是没有标题的对话框:读屏名取触发按钮的名字(R1 审计)。
    expect(panel()!.getAttribute("role")).toBe("dialog")
    expect(panel()!.getAttribute("aria-label")).toBe("账户与偏好")
    const lines = menuLines()
    expect(lines[0]).toBe("已登录")
    expect(lines).toContain("平台计费")
    expect(lines).toContain("专业版")
    expect(lines).not.toContain("未登录")
    expect(lines).not.toContain("登录 / 注册")
    expect(lines).toContain("退出登录")
    // 剩余与重置时间是相邻的两段(间距由样式给),文字里紧挨着。
    expect(lines.some((line) => line.startsWith("7 天额度 剩余 62 额度") && line.endsWith("重置"))).toBe(true)
    // 额度条按已用画(读屏读百分比)。
    expect(panel()!.querySelector("[role='meter']")?.getAttribute("aria-valuenow")).toBe("38")
    // I-24:平台仍给 window5h,弹层不写 5 小时额度。
    expect(lines.join("\n")).not.toMatch(/5 ?小时/)
    expect(lines.join("\n")).not.toContain("免费额度")
    expect(lines).toContain("余额 ¥1,284.50")
    // #2000:界面上不写「token」,用量按万写。
    expect(lines).toContain("今日用量 1.2 万")
    expect(lines.join("\n")).not.toMatch(/token|词元/i)
    // 会员给「充值」与「管理订阅」,不给「查看套餐」;没有走势数据不画近 14 天。
    expect(lines).not.toContain("查看套餐")
    expect(lines).toContain("充值")
    expect(lines).toContain("管理订阅")
    expect(lines.some((line) => line.startsWith("近 "))).toBe(false)

    await chooseItem("账户与用量")
    expect(shell.shellMode()).toBe("settings")
    expect(shell.settingsSectionNow()).toBe("account")
    expect(panel(), "点了「账户与用量」弹层应收起").toBeNull()
    shell.setShellMode("chat")
  })

  test("没有会员:徽标写「未开通会员」,给「查看套餐」与「充值」;两者都先标记过期再打开钱包页,回到窗口一定重取", async () => {
    const series = Array.from({ length: 20 }, (_, i) => ({ date: `2026-12-${String(i + 1).padStart(2, "0")}`, tokens: (i + 1) * 10_000 }))
    const main = accountMain(signedIn, { ...activeSummary, plan: { id: "none", status: "none" }, usageSeries: series })
    await mountMenu(main.seen)
    await openMenu()
    const lines = menuLines()
    expect(lines).toContain("未开通会员")
    expect(lines).toContain("余额 ¥1,284.50")
    // I-24:免费用户只说明每月有免费额度,不写数额。
    expect(lines).toContain("会员 免费用户每月有免费额度")
    expect(lines.filter((line) => line.includes("免费额度") && /\d/.test(line))).toEqual([])
    expect(lines).not.toContain("管理订阅")
    // 近 14 天走势只取最后 14 个点。
    expect(lines.some((line) => line.startsWith("近 14 天"))).toBe(true)
    expect(panel()!.querySelector(".ui-spark")?.getAttribute("aria-label")).toContain("7.0 万")

    await chooseItem("查看套餐")
    expect(main.seen.billing).toEqual(["subscription"])
    let beforeFocus = main.seen.summary
    window.dispatchEvent(new Event("focus"))
    await flush(30)
    expect(main.seen.summary).toBe(beforeFocus + 1)

    await openMenu()
    await chooseItem("充值")
    expect(main.seen.billing).toEqual(["subscription", "recharge"])
    beforeFocus = main.seen.summary
    window.dispatchEvent(new Event("focus"))
    await flush(30)
    expect(main.seen.summary).toBe(beforeFocus + 1)
  })

  test("设置、外观三段、检查更新、帮助与反馈各走自己的入口;版本号点一下复制完整构建标识并写「已复制」", async () => {
    const main = accountMain(loggedOut)
    const copied: string[] = []
    const clipboard = Object.getOwnPropertyDescriptor(navigator, "clipboard")
    Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText: async (value: string) => void copied.push(value) } })
    try {
      await mountMenu(main.seen)
      await openMenu()
      expect(buttonOf("版本 0.3.9"), "弹层底部没有版本号").toBeDefined()
      // 外观:当前方案是浅色,点「深色」只切方案、弹层不收起。
      const segment = [...panel()!.querySelectorAll(".ui-seg-item")].map((node) => text(node))
      expect(segment).toEqual(["浅色", "深色", "系统"])
      await chooseItem("深色")
      expect(main.seen.schemes).toEqual(["dark"])
      expect(panel(), "切外观不该收起弹层").not.toBeNull()

      await chooseItem("版本 0.3.9")
      const { formatBuildIdentity } = await import("../src/shared/build-identity")
      expect(copied).toEqual([formatBuildIdentity(IDENTITY)])
      expect(buttonOf("已复制"), "复制后没有写「已复制」").toBeDefined()
      expect(panel(), "复制版本号不该收起弹层").not.toBeNull()

      await chooseItem("帮助与反馈")
      expect(main.seen.links).toEqual(["https://codepuppy.cn/feedback"])
      await openMenu()
      await chooseItem("检查更新")
      expect(main.seen.checks).toBe(1)
      await openMenu()
      await chooseItem("设置")
      expect(main.seen.settings).toBe(1)
    } finally {
      if (clipboard) Object.defineProperty(navigator, "clipboard", clipboard)
      else delete (navigator as unknown as { clipboard?: unknown }).clipboard
    }
  })

  // R1 审计:弹层开着时账户现值才回来 ⇒ 键盘焦点所在的「退出登录」节点不能被拆掉重建(焦点会掉到 body)。
  test("弹层开着、焦点在「退出登录」上之后账户现值才回来:焦点仍在同一个节点上,照样退出", async () => {
    const main = accountMain(signedIn)
    const replies: Array<(summary: AccountSummary) => void> = []
    ;(window as unknown as { api: { account: { summary: () => Promise<AccountSummary> } } }).api.account.summary = () => {
      main.seen.summary++
      return new Promise<AccountSummary>((resolve) => replies.push(resolve))
    }
    await mountMenu(main.seen)
    await openMenu()
    expect(replies.length, "打开弹层应发出一次取值").toBe(1)
    const logout = buttonOf("退出登录")!
    logout.focus()
    expect(document.activeElement).toBe(logout)

    replies[0]!(activeSummary)
    await flush(30)
    expect(menuLines()).toContain("余额 ¥1,284.50")
    expect(logout.isConnected, "「退出登录」的节点被拆掉重建了").toBe(true)
    expect(document.activeElement, "焦点掉出了弹层").toBe(logout)

    click(logout)
    await flush(30)
    expect(main.seen.logout).toBe(1)
  })

  // #2000:手机号登录没有邮箱 ⇒ 名字写打码手机号、头像写它的第一个字(与设置「账户与用量」同一个写法)。
  // 已登录的旧会话是续期时才拿到手机号的:那一次推送必须送达弹层,否则要重新登录才看得到。
  test("#2000 手机号登录没有邮箱:续期带来打码手机号后,头像与身份栏写它", async () => {
    const main = accountMain(signedIn)
    await mountMenu(main.seen)
    expect(host.querySelector('[role="img"]')?.getAttribute("aria-label")).toBe("已登录")

    await main.set({ ...signedIn, account: { phone: "138****0002" } })
    expect(host.querySelector('[role="img"]')?.getAttribute("aria-label")).toBe("138****0002")
    expect(text(host.querySelector('[role="img"]'))).toBe("1")
    await openMenu()
    expect(menuLines()[0]).toBe("138****0002")
  })

  test("换号、登出之后弹层不再显示上一个账号的数", async () => {
    const accountA: AuthState = { ...signedIn, account: { email: "a@example.com" } }
    const main = accountMain(accountA)
    await mountMenu(main.seen)
    await openMenu()
    expect(menuLines()[0]).toBe("a@example.com")
    expect(menuLines()).toContain("余额 ¥1,284.50")

    await main.set({ ...signedIn, identityEpoch: 2, account: { email: "b@example.com" } })
    expect(menuLines()[0]).toBe("b@example.com")
    expect(menuLines()).not.toContain("余额 ¥1,284.50")
    expect(accountState.accountSummary()).toBeNull()

    await main.set(loggedOut)
    expect(menuLines()).toContain("未登录")
    expect(menuLines().some((line) => line.startsWith("余额") || line.startsWith("今日") || line === "专业版")).toBe(false)
  })
})

// DESIGN-v033-core-reliability §4.1 I-A1(#1918 #1919 #1920):连接门在首次就绪之后不再卸载工作台;断连只在工作台上方显示非阻断横幅,
// 沿用现有文案与动作。反向验证:门改回 `<Show when={healthy() === true}>` ⇒「重连期间工作台不卸载」这一条转红。
describe("引擎连接门", () => {
  type Phase = "cold-booting" | "unreachable" | "ready" | "reconnecting"
  const LOCAL_ENGINE = { type: "sidecar", variant: "base", http: { url: "http://127.0.0.1:4096" }, displayName: "本机" }
  function gateEngine(options: { local?: boolean; check?: () => Promise<boolean>; current?: object } = {}) {
    const [connection, setConnection] = createSignal({ phase: "cold-booting" as Phase, since: 0, quietProbeFailures: 0, everReady: false })
    const calls = { checks: 0, switched: [] as string[], chosen: [] as string[] }
    const engine = {
      connection: () => connection(),
      healthy: () => connection().phase === "ready",
      pollHealth: () => () => {},
      checkHealth: async () => (calls.checks++, (await options.check?.()) ?? false),
      isLocal: () => options.local ?? true,
      list: [
        { type: "sidecar", variant: "base", http: { url: "http://127.0.0.1:4096" }, displayName: "本机" },
        { type: "http", http: { url: "http://10.0.0.2:4096" }, displayName: "工作站" },
      ],
      key: "sidecar",
      current: options.current ?? (options.local === false ? { type: "http", http: { url: "http://10.0.0.2:4096" }, displayName: "工作站" } : LOCAL_ENGINE),
      setActive: (key: string) => void calls.switched.push(key),
      choose: (key: string) => void calls.chosen.push(key),
    }
    const set = (phase: Phase, everReady: boolean) => setConnection({ phase, since: 0, quietProbeFailures: phase === "ready" ? 0 : 2, everReady })
    return { engine: engine as never, set, calls }
  }

  test("冷启动显示启动这一屏;从未就绪且连不上,同一屏换成标题与「重新启动」,有别的服务器时多「换到 …」,工作台不挂", async () => {
    const shell = await import("../src/renderer/shell/index")
    const gate = gateEngine()
    let built = 0
    mount(() =>
      shell.EngineGate({
        engine: gate.engine,
        restartEngine: async () => true,
        get children() {
          built++
          const node = document.createElement("div")
          node.setAttribute("data-test-workbench", "")
          return node
        },
      }),
    )
    // 0.3.7 #startup-screen:与窗口启动引导同一个 StartupScreen —— 一张 44×44 品牌图、一句状态,没有别的图。
    const screen = host.querySelector('[data-engine-gate="starting"] .ui-startup')
    expect(screen).not.toBeNull()
    expect([...host.querySelectorAll("img")].map((img) => [img.getAttribute("width"), img.getAttribute("height")])).toEqual([["44", "44"]])
    expect(text(screen!.querySelector(".lbl"))).toBe("正在启动工作台…")
    expect(host.querySelectorAll("button")).toHaveLength(0)
    gate.set("unreachable", false)
    await flush()
    expect(host.querySelector('[data-engine-gate="unreachable"] .ui-startup.is-failed')).toBe(screen)
    expect(text(screen!.querySelector(".title"))).toBe("本地引擎未能启动")
    expect([...host.querySelectorAll("button")].map((button) => text(button))).toEqual(["换到 工作站", "重新启动"])
    expect(host.querySelector("[data-test-workbench]")).toBeNull()
    expect(built).toBe(0)
    // #1951:「换到 …」是用户明确选服务器 ⇒ 同时改用户在浏览的服务器(choose),不只是活动服务器。
    click([...host.querySelectorAll("button")].find((button) => text(button) === "换到 工作站"))
    await flush()
    expect(gate.calls.chosen).toHaveLength(1)
    expect(gate.calls.switched).toEqual([])
  })

  test("首次就绪之后重连期间工作台不卸载:同一个节点留着,上方横幅给重试;回到就绪横幅消失", async () => {
    const shell = await import("../src/renderer/shell/index")
    const gate = gateEngine()
    let built = 0
    let released = 0
    mount(() =>
      shell.EngineGate({
        engine: gate.engine,
        restartEngine: async () => true,
        get children() {
          built++
          solid.onCleanup(() => released++)
          const node = document.createElement("div")
          node.setAttribute("data-test-workbench", "")
          return node
        },
      }),
    )
    gate.set("ready", true)
    await flush()
    const workbench = host.querySelector("[data-test-workbench]")
    expect(workbench).not.toBeNull()
    expect(host.querySelector(".ui-banner")).toBeNull()
    gate.set("reconnecting", true)
    await flush()
    expect(host.querySelector("[data-test-workbench]")).toBe(workbench)
    expect([built, released]).toEqual([1, 0])
    const banner = host.querySelector(".ui-banner")
    expect(text(banner)).toContain("连不上引擎")
    const retry = [...banner!.querySelectorAll("button")].find((button) => text(button) === "重试")
    click(retry)
    await flush()
    expect(gate.calls.checks).toBe(1)
    gate.set("ready", true)
    await flush()
    expect(host.querySelector(".ui-banner")).toBeNull()
    expect(host.querySelector("[data-test-workbench]")).toBe(workbench)
    expect([built, released]).toEqual([1, 0])
  })

// UX-06:过去「重启本地引擎」走 platform.restart —— 杀掉引擎再把整个应用退出重开,横幅答应留着的草稿与终端跟着没了;
// 看的是别的服务器时也给这个按钮;「重试」点了没有任何动静。
describe("连接门的动作(UX-06)", () => {
  const shellGate = async (gate: ReturnType<typeof gateEngine>, restartEngine?: () => Promise<boolean>) => {
    const shell = await import("../src/renderer/shell/index")
    mount(() => shell.EngineGate({ engine: gate.engine, restartEngine, children: document.createElement("div") }))
    gate.set("unreachable", false)
    await flush()
  }
  const button = (label: string) => [...host.querySelectorAll("button")].find((node) => text(node) === label)
  const win = window as unknown as { api?: Record<string, unknown> }
  let saved: Record<string, unknown> | undefined
  /** 本组用例的 window.api:在原有桩上换掉恢复与重开应用这几个口子,用完放回。 */
  const stubApi = (overrides: Record<string, unknown>) => (win.api = { ...(saved ?? {}), ...overrides })
  beforeEach(() => {
    saved = win.api
  })
  afterEach(() => {
    win.api = saved
  })

  test("「重新启动」只重启本机引擎进程:不杀引擎、不退出重开应用;按钮原地转圈到结果回来", async () => {
    const calls = { retry: 0, relaunch: 0, kill: 0 }
    let finish: ((ok: boolean) => void) | undefined
    stubApi({
      recovery: { retryEngine: () => (calls.retry++, new Promise<boolean>((resolve) => (finish = resolve))) },
      relaunch: () => void calls.relaunch++,
      killSidecar: async () => void calls.kill++,
    })
    const gate = gateEngine()
    await shellGate(gate)
    click(button("重新启动"))
    await flush()
    expect(calls).toEqual({ retry: 1, relaunch: 0, kill: 0 })
    expect(button("重新启动")?.getAttribute("aria-busy")).toBe("true")
    finish!(true)
    await flush()
    expect(button("重新启动")?.getAttribute("aria-busy")).toBeNull()
    expect(gate.calls.checks).toBe(1)
  })

  test("引擎没能重启:按钮恢复,并说没能重启", async () => {
    const ds = await import("../src/renderer/design-system/index")
    stubApi({ recovery: { retryEngine: async () => false } })
    const gate = gateEngine()
    const shell = await import("../src/renderer/shell/index")
    mount(() => [ds.Toaster(), shell.EngineGate({ engine: gate.engine, children: document.createElement("div") })])
    gate.set("unreachable", false)
    await flush()
    click(button("重新启动"))
    await flush(50)
    expect(text(document.body)).toContain("没能重启本地引擎")
    expect(button("重新启动")?.getAttribute("aria-busy")).toBeNull()
  })

  test("看的是别的服务器:标题「连不上引擎」带它的地址,只给重试,不给「重新启动」", async () => {
    const gate = gateEngine({ local: false })
    await shellGate(gate, async () => true)
    expect(text(host.querySelector(".ui-startup .title"))).toBe("连不上引擎")
    expect(text(host.querySelector(".ui-startup .lbl.err"))).toBe("10.0.0.2:4096")
    expect(button("重试")).toBeDefined()
    expect(button("重新启动")).toBeUndefined()
  })

  // 复审 7:后台自动化引擎也在本机回环地址上(isLocal 为真),但 retry-engine 重启的是内置引擎 —— 看自动化会话时
  // 给这个按钮,点了重启的是另一台。
  test("看的是后台自动化引擎的会话:不给「重新启动」", async () => {
    const gate = gateEngine({ current: { type: "http", http: { url: "http://127.0.0.1:52011" }, displayName: "自动化" } })
    await shellGate(gate, async () => true)
    expect(button("重试")).toBeDefined()
    expect(button("重新启动")).toBeUndefined()
  })

  test("「重试」点了原地转圈,探活回来再恢复", async () => {
    let answer: ((ok: boolean) => void) | undefined
    const gate = gateEngine({ local: false, check: () => new Promise<boolean>((resolve) => (answer = resolve)) })
    await shellGate(gate)
    click(button("重试"))
    await flush()
    expect(gate.calls.checks).toBe(1)
    expect(button("重试")?.getAttribute("aria-busy")).toBe("true")
    answer!(false)
    await flush()
    expect(button("重试")?.getAttribute("aria-busy")).toBeNull()
  })
})
})

// U03:main 广播登录失败(auth-error),过去没有任何界面接它 —— 浏览器里点完登录回来,应用毫无反应。
// 反向验证:根外壳不挂 AuthErrorNotice(或它不订阅)⇒ 两条都红(没有提示、没有「重新登录」)。
describe("登录失败的提示", () => {
  test("登录回调失败 ⇒ 说清楚并给「重新登录」,点它重新发起登录;提示等用户处理不自己消失", async () => {
    const shell = await import("../src/renderer/shell/index")
    const ds = await import("../src/renderer/design-system/index")
    let emit: ((e: { code: "exchange_failed" | "contract_incompatible" }) => void) | undefined
    let signIns = 0
    mount(() => [
      ds.Toaster(),
      shell.AuthErrorNotice({ subscribe: (listener) => ((emit = listener as never), () => (emit = undefined)), signIn: () => void signIns++ }),
    ])
    await flush()
    expect(emit, "根外壳没订阅登录失败").toBeDefined()
    emit!({ code: "exchange_failed" })
    await flush(50)
    expect(text(document.body)).toContain("登录没有完成")
    expect(text(document.body)).toContain("没能连上服务，请检查网络后再试一次。")
    const retry = [...document.querySelectorAll("button")].find((button) => text(button) === "重新登录")
    expect(retry, "没有「重新登录」").toBeDefined()
    click(retry)
    await flush()
    expect(signIns).toBe(1)
  })

  test("版本不兼容 ⇒ 说要更新,不给一个注定再失败的「重新登录」", async () => {
    const shell = await import("../src/renderer/shell/index")
    const ds = await import("../src/renderer/design-system/index")
    let emit: ((e: { code: "contract_incompatible" }) => void) | undefined
    mount(() => [ds.Toaster(), shell.AuthErrorNotice({ subscribe: (listener) => ((emit = listener as never), () => {}), signIn: () => {} })])
    await flush()
    emit!({ code: "contract_incompatible" })
    await flush(50)
    expect(text(document.body)).toContain("当前版本需要更新后才能登录。")
    expect([...document.querySelectorAll("button")].some((button) => text(button) === "重新登录")).toBe(false)
  })
})
