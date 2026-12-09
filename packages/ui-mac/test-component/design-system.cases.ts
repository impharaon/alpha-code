// #1909 设计系统真组件用例:用 babel-preset-solid 编译真实组件,在 happy-dom 里挂载,只断言用户看得到、
// 读屏读得到、点得到的结果。独立进程运行(mock.module("solid-js") 会污染同进程其它文件),宿主见
// src/renderer/subprocess-cases.test.ts。
//
// 反向验证(实测):把 AsyncBoundary 的静默期去掉 ⇒「先静默」那条转红;把 Button 的禁用原因从 aria-describedby 摘掉
// ⇒「禁用原因」那条转红;把 SchemaForm 的提交前校验去掉 ⇒「必填未填不提交」那条转红。
import { afterEach, beforeEach, describe, expect, mock, test } from "bun:test"
import { transformAsync } from "@babel/core"
import presetTypescript from "@babel/preset-typescript"
import { GlobalRegistrator } from "@happy-dom/global-registrator"
import presetSolid from "babel-preset-solid"
import type { ShellModule } from "../src/renderer/design-system/spatial/app-shell"

GlobalRegistrator.register()
const solid = await import("solid-js/dist/solid.js")
mock.module("solid-js", () => solid)
const solidWeb = await import("solid-js/web/dist/web.js")
mock.module("solid-js/web", () => solidWeb)
const solidStore = await import("solid-js/store/dist/store.js")
mock.module("solid-js/store", () => solidStore)
const { createSignal } = solid
const { render } = solidWeb

Bun.plugin({
  name: "design-system-component-tests",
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
  },
})

const ds = await import("../src/renderer/design-system/index")
type AsyncState<T> = import("../src/renderer/design-system/contracts").AsyncState<T>
type Status = import("../src/renderer/design-system/contracts").Status

let host: HTMLDivElement
let dispose: (() => void) | undefined
const flush = (ms = 0) => new Promise((resolve) => setTimeout(resolve, ms))
const mount = (view: () => unknown) => {
  dispose = render(view as () => Element, host)
}
const text = (node: Element | null | undefined) => node?.textContent?.replace(/\s+/g, " ").trim() ?? ""
const click = (node: Element | null | undefined) => (node as HTMLElement).dispatchEvent(new MouseEvent("click", { bubbles: true }))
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

describe("StatusIndicator", () => {
  test("七态闭集各自有可读文字与 data-status", () => {
    mount(() => ds.STATUSES.map((status: Status) => ds.StatusIndicator({ status })))
    const nodes = [...host.querySelectorAll(".ui-status")]
    expect(nodes.map((node) => node.getAttribute("data-status"))).toEqual([...ds.STATUSES])
    expect(nodes.map((node) => text(node))).toEqual(ds.STATUSES.map((status: Status) => ds.STATUS_LABEL[status]))
  })
  test("闭集外的值(IPC 漂移)显示为失败并带原值,不静默上色", () => {
    mount(() => ds.StatusIndicator({ status: "paused" as Status }))
    const node = host.querySelector(".ui-status")
    expect(node?.getAttribute("data-status")).toBe("error")
    expect(text(node)).toBe("未知状态:paused")
  })
})

describe("AsyncBoundary", () => {
  test("loading 先静默,超过静默期才出骨架;之后 ready / empty / error 各自呈现,重试可点", async () => {
    const [state, setState] = createSignal<AsyncState<string>>({ phase: "loading" })
    let retried = 0
    mount(() => ds.AsyncBoundary({ get state() { return state() }, quietMs: 40, empty: "这里还没有内容", children: (value: string) => `内容:${value}` }))
    await flush(5)
    expect(host.querySelector("[data-phase='loading']")).toBeNull()
    expect(text(host)).toBe("")
    await flush(60)
    expect(host.querySelector("[data-phase='loading'] .ui-skel")).not.toBeNull()
    setState({ phase: "ready", value: "三条" })
    expect(text(host)).toBe("内容:三条")
    setState({ phase: "empty" })
    expect(text(host)).toBe("这里还没有内容")
    setState({ phase: "error", message: "网络断开", retry: () => retried++ })
    const alert = host.querySelector("[role='alert']")
    expect(text(alert)).toContain("网络断开")
    click(alert?.querySelector("button"))
    expect(retried).toBe(1)
  })
  test("ready 期间值换了就按新值重画(重取、推送);同一个值反复读不重画", async () => {
    const [state, setState] = createSignal<AsyncState<{ label: string }>>({ phase: "loading" })
    let renders = 0
    mount(() => ds.AsyncBoundary({ get state() { return state() }, quietMs: 40, children: (value: { label: string }) => (renders++, `状态:${value.label}`) }))
    const missing = { label: "未安装" }
    setState({ phase: "ready", value: missing })
    expect(text(host)).toBe("状态:未安装")
    setState({ phase: "ready", value: missing })
    expect(renders).toBe(1)
    setState({ phase: "ready", value: { label: "就绪" } })
    expect(text(host)).toBe("状态:就绪")
    expect(renders).toBe(2)
  })
  test("短等待不闪:静默期内就结束的加载从不出现骨架", async () => {
    const [state, setState] = createSignal<AsyncState<number>>({ phase: "loading" })
    mount(() => ds.AsyncBoundary({ get state() { return state() }, quietMs: 40, children: (value: number) => String(value) }))
    await flush(10)
    setState({ phase: "ready", value: 7 })
    await flush(60)
    expect(host.querySelector(".ui-skel")).toBeNull()
    expect(text(host)).toBe("7")
  })
})

describe("禁用原因(DisabledReason)", () => {
  test("禁用按钮仍可聚焦,原因经 aria-describedby 可读,点击不触发;不用原生 title", async () => {
    let clicked = 0
    mount(() => ds.Button({ disabledReason: ds.disabledReason("先登录才能同步"), onClick: () => clicked++, children: "同步" }))
    const button = host.querySelector("button")!
    expect(button.getAttribute("aria-disabled")).toBe("true")
    expect(button.hasAttribute("disabled")).toBe(false)
    expect(button.hasAttribute("title")).toBe(false)
    const described = document.getElementById(button.getAttribute("aria-describedby") ?? "")
    expect(text(described)).toBe("先登录才能同步")
    click(button)
    expect(clicked).toBe(0)
    button.focus()
    button.dispatchEvent(new FocusEvent("focusin", { bubbles: true }))
    await flush(20)
    expect(text(document.querySelector(".ui-tooltip"))).toContain("先登录才能同步")
  })
})

describe("R1 修复:Slider / RadioGroup", () => {
  test("Slider 受控:按键改值后失焦,值留住并只在确定时回调一次(R1:曾弹回初值)", async () => {
    const committed: number[] = []
    const [value, setValue] = createSignal(5)
    mount(() =>
      ds.Slider({
        label: "推理档位",
        min: 0,
        max: 10,
        get value() {
          return value()
        },
        onChange: (v: number) => {
          committed.push(v)
          setValue(v)
        },
      }),
    )
    const thumb = host.querySelector("[role='slider']") as HTMLElement
    thumb.dispatchEvent(new FocusEvent("focus"))
    thumb.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowRight", bubbles: true }))
    thumb.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowRight", bubbles: true }))
    expect(thumb.getAttribute("aria-valuenow")).toBe("7")
    expect(committed).toEqual([])
    thumb.dispatchEvent(new FocusEvent("blur"))
    await flush()
    expect(committed).toEqual([7])
    expect(thumb.getAttribute("aria-valuenow")).toBe("7")
    setValue(2)
    expect(thumb.getAttribute("aria-valuenow")).toBe("2")
  })
  test("RadioGroup 带禁用原因的项:可聚焦、读得到原因、选不中(R1:原生 disabled 让它键盘不可达)", () => {
    const changes: string[] = []
    mount(() =>
      ds.RadioGroup({
        label: "运行权限",
        value: "ask",
        options: [
          { value: "ask", label: "请求审批" },
          { value: "full", label: "全部批准", disabledReason: ds.disabledReason("自动化任务不能使用这一档") },
        ],
        onChange: (v: string) => changes.push(v),
      }),
    )
    const [ask, full] = [...host.querySelectorAll("input[type='radio']")] as HTMLInputElement[]
    expect(full!.disabled).toBe(false)
    expect(full!.getAttribute("aria-disabled")).toBe("true")
    expect(text(document.getElementById(full!.getAttribute("aria-describedby") ?? ""))).toBe("自动化任务不能使用这一档")
    full!.focus()
    expect(document.activeElement).toBe(full)
    click(full)
    full!.dispatchEvent(new Event("change", { bubbles: true }))
    expect(changes).toEqual([])
    expect(ask!.checked).toBe(true)
    expect(ask!.getAttribute("aria-describedby")).toBeNull()
  })
})

describe("Tabs 键盘契约(C21 AC2)", () => {
  test("横排:←→ / Home / End 切页签;↑↓ 与带修饰键的方向键不切、不阻止默认行为、照常冒泡到窗口", async () => {
    const [value, setValue] = createSignal<"a" | "b" | "c">("a")
    const item = (key: "a" | "b" | "c") => ({ value: key, label: key.toUpperCase(), content: () => `panel-${key}` })
    mount(() => ds.Tabs({ label: "测试页签", value: value(), onChange: setValue, items: [item("a"), item("b"), item("c")] }))
    await flush()
    const tab = (key: string) => host.querySelector<HTMLElement>(`.ui-tab[data-key='${key}']`)!
    const seen: string[] = []
    const onWindow = (event: KeyboardEvent) => seen.push(event.key)
    window.addEventListener("keydown", onWindow)
    const press = (key: string, init: KeyboardEventInit = {}) => {
      const event = new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true, ...init })
      ;(document.activeElement as HTMLElement).dispatchEvent(event)
      return event
    }
    try {
      tab("a").focus()
      // 导航键仍归页签条:切页签并阻止默认行为。
      expect(press("ArrowRight").defaultPrevented).toBe(true)
      await flush()
      expect(value()).toBe("b")
      expect(document.activeElement).toBe(tab("b"))
      press("End")
      await flush()
      expect(value()).toBe("c")
      press("Home")
      await flush()
      expect(value()).toBe("a")

      // 不归页签条的键:原样交还。
      const passThrough = [
        press("ArrowDown"),
        press("ArrowUp"),
        press("ArrowRight", { ctrlKey: true, altKey: true }),
        press("ArrowLeft", { metaKey: true }),
        press("End", { altKey: true }),
      ]
      await flush()
      expect(passThrough.map((event) => event.defaultPrevented)).toEqual([false, false, false, false, false])
      expect(value()).toBe("a")
      expect(document.activeElement).toBe(tab("a"))
      expect(seen.slice(-5)).toEqual(["ArrowDown", "ArrowUp", "ArrowRight", "ArrowLeft", "End"])
    } finally {
      window.removeEventListener("keydown", onWindow)
    }
  })
})

describe("Tabs.fill(#1929)", () => {
  test("fill 时页签根带 ui-tabs-root fill,页签面板是根的直接子元素;不传时没有 fill", async () => {
    const item = (key: "a" | "b") => ({ value: key, label: key.toUpperCase(), content: () => `panel-${key}` })
    mount(() => [
      ds.Tabs({ label: "铺满", value: "a", onChange: () => {}, items: [item("a"), item("b")], fill: true, class: "extra" }),
      ds.Tabs({ label: "不铺满", value: "a", onChange: () => {}, items: [item("a"), item("b")] }),
    ])
    await flush()
    const [filled, plain] = [...host.querySelectorAll<HTMLElement>("[role='tablist']")].map((list) => list.parentElement!)
    expect([...filled!.classList]).toEqual(expect.arrayContaining(["ui-tabs-root", "fill", "extra"]))
    expect(filled!.querySelector(":scope > [role='tabpanel']")?.textContent).toBe("panel-a")
    expect(plain!.classList.contains("fill")).toBe(false)
  })
})

describe("Tree 的 Tab 入口(#1994)", () => {
  // 只有一行在 Tab 序里(roving tabindex)。刷新后焦点所在的那一行没了,第一行接过 Tab 入口,键盘照样进得了树。
  test("焦点所在的行在刷新后消失:第一行变成唯一 tabIndex=0 的行", async () => {
    const node = (id: string) => ({ id, label: id })
    const [nodes, setNodes] = createSignal([node("a.md"), node("b.md"), node("c.md")])
    mount(() => ds.Tree({ label: "文件", get nodes() { return nodes() }, onSelect: () => {} }))
    await flush()
    const row = (id: string) => host.querySelector<HTMLElement>(`[data-tree-id="${id}"]`)!
    const stops = () => [...host.querySelectorAll<HTMLElement>("[role='treeitem']")].filter((item) => item.tabIndex === 0).map((item) => item.dataset.treeId)
    row("a.md").focus()
    row("a.md").dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowDown", bubbles: true }))
    await flush()
    expect(stops()).toEqual(["b.md"])
    setNodes([node("a.md"), node("c.md")])
    await flush()
    expect(stops()).toEqual(["a.md"])
  })
})

describe("左栏调宽与项目标题(#1927)", () => {
  const sep = () => host.querySelector<HTMLElement>(".ui-app-shell [role='separator']")
  const shellRoot = () => host.querySelector<HTMLElement>(".ui-app-shell")!

  test("AppShell 在左栏右缘挂受控分隔条:拖动实时 onMove、松手 onCommit,按键 ±16;有效宽度只写在根上的 --ui-sidebar-w", async () => {
    const [width, setWidth] = createSignal(300)
    const moves: number[] = []
    const commits: number[] = []
    mount(() =>
      ds.AppShell({
        modules: [{ id: "chat", label: "对话", icon: "message" }],
        mode: "chat",
        onModeChange: () => {},
        pages: { chat: () => "主区" },
        sidebar: ds.ContextualSidebar({ label: "左栏", children: "列表" }),
        get sidebarWidth() {
          return width()
        },
        sidebarResize: {
          min: 200,
          max: () => 520,
          onMove: (next: number) => {
            moves.push(next)
            setWidth(next)
          },
          onCommit: (next: number) => commits.push(next),
        },
      }),
    )
    await flush()
    expect(shellRoot().style.getPropertyValue("--ui-sidebar-w")).toBe("300px")
    expect([sep()!.getAttribute("aria-valuemin"), sep()!.getAttribute("aria-valuemax"), sep()!.getAttribute("aria-valuenow")]).toEqual(["200", "520", "300"])
    expect(sep()!.getAttribute("aria-orientation")).toBe("vertical")

    sep()!.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, cancelable: true, clientX: 300 }))
    window.dispatchEvent(new PointerEvent("pointermove", { clientX: 360 }))
    await flush()
    expect(shellRoot().style.getPropertyValue("--ui-sidebar-w")).toBe("360px")
    expect(commits).toEqual([])
    window.dispatchEvent(new PointerEvent("pointermove", { clientX: 900 }))
    window.dispatchEvent(new PointerEvent("pointerup", { clientX: 900 }))
    await flush()
    expect(moves).toEqual([360, 520])
    expect(commits).toEqual([520])
    expect(sep()!.getAttribute("aria-valuenow")).toBe("520")

    sep()!.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowLeft", bubbles: true, cancelable: true }))
    await flush()
    expect(commits).toEqual([520, 504])
    expect(shellRoot().style.getPropertyValue("--ui-sidebar-w")).toBe("504px")
  })

  // 外壳给「自动化」挂上 / 换掉红色个数时传进来的是新的模式对象:按钮与那一页都按模式 id 留着,不因角标重建 ——
  // 否则自动化页一挂上就读清单 → 个数换新对象 → 页面重挂 → 再读清单,死循环;编辑到一半的表单也会被冲掉。
  test("窄轨角标变化只更新角标:按钮与已挂的页面不重建;placement end 的模式排在空白之后", async () => {
    const [badge, setBadge] = createSignal<number | undefined>(undefined)
    let pageMounts = 0
    mount(() =>
      ds.AppShell({
        get modules(): ShellModule<"chat" | "automations" | "settings">[] {
          return [
            { id: "chat", label: "对话", icon: "message" },
            { id: "automations", label: "自动化", icon: "clock", badge: badge(), badgeLabel: `${badge()} 个任务上次运行失败` },
            { id: "settings", label: "设置", icon: "settings", placement: "end" },
          ]
        },
        mode: "automations",
        onModeChange: () => {},
        pages: { chat: () => "对话页", automations: () => (pageMounts++, "自动化页"), settings: () => "设置页" },
      }),
    )
    await flush()
    const button = () => host.querySelector('.rail [aria-label="自动化"]')
    const first = button()
    const order = () => [...host.querySelector(".rail")!.children].map((node) => (node.classList.contains("rail-grow") ? "—" : (node.querySelector("[aria-label]") ?? node).getAttribute("aria-label")))
    expect(order()).toEqual(["对话", "自动化", "—", "设置"])
    setBadge(2)
    await flush()
    expect(button()?.querySelector(".ui-badge")?.textContent).toBe("2")
    setBadge(3)
    await flush()
    expect(button()?.querySelector(".ui-badge")?.textContent).toBe("3")
    expect(button(), "角标一变按钮就重建了").toBe(first)
    expect(pageMounts, "角标一变自动化页就重挂了").toBe(1)
  })

  test("没有左栏时没有分隔条;不传 sidebarWidth 时根上不写 --ui-sidebar-w", async () => {
    mount(() => ds.AppShell({ modules: [{ id: "chat", label: "对话", icon: "message" }], mode: "chat", onModeChange: () => {}, pages: { chat: () => "主区" } }))
    await flush()
    expect(sep()).toBeNull()
    expect(shellRoot().style.getPropertyValue("--ui-sidebar-w")).toBe("")
  })

  test("SidebarSection 可收起:只有标题是带 aria-expanded 的按钮,操作按钮是它的兄弟不嵌套;收起时不渲染子项", async () => {
    const [collapsed, setCollapsed] = createSignal(false)
    let toggles = 0
    mount(() =>
      ds.SidebarSection({
        title: "app",
        get collapsible() {
          return { collapsed: collapsed(), onToggle: () => (toggles++, setCollapsed(!collapsed())) }
        },
        actions: ds.IconButton({ icon: "more", label: "app 的操作", onClick: () => {} }),
        children: ds.SidebarItem({ label: "修复登录", onSelect: () => {}, sub: true }),
      }),
    )
    await flush()
    const title = () => [...host.querySelectorAll<HTMLButtonElement>("button[aria-expanded]")]
    expect(title().length).toBe(1)
    expect(text(title()[0])).toBe("app")
    expect(title()[0].getAttribute("aria-expanded")).toBe("true")
    expect(title()[0].querySelector("button")).toBeNull()
    expect(host.querySelector("[aria-label='app 的操作']")!.closest("button[aria-expanded]")).toBeNull()
    expect(text(host)).toContain("修复登录")
    click(title()[0])
    await flush()
    expect(toggles).toBe(1)
    expect(title()[0].getAttribute("aria-expanded")).toBe("false")
    expect(text(host)).not.toContain("修复登录")
  })
})

describe("SettingRow", () => {
  test("idle / saving / saved / error 四态在行尾就地呈现,失败只标这一行并给重试", () => {
    const [status, setStatus] = createSignal<"idle" | "saving" | "saved" | "error">("idle")
    let retried = 0
    mount(() => ds.SettingRow({ title: "主题", get status() { return status() }, error: "写入失败", onRetry: () => retried++, control: "控件" }))
    const row = () => host.querySelector(".sr-row")!
    expect(row().querySelector(".save")).toBeNull()
    setStatus("saving")
    expect(text(row().querySelector(".save"))).toBe("正在保存")
    setStatus("saved")
    expect(text(row().querySelector(".save.ok"))).toBe("已保存")
    setStatus("error")
    expect(row().classList.contains("is-error")).toBe(true)
    expect(text(row().querySelector(".save.err"))).toBe("写入失败")
    click([...row().querySelectorAll("button")].find((b) => text(b) === "重试"))
    expect(retried).toBe(1)
  })
})

// #1941(DESIGN-v033-shell-layout-a11y §4.14):读屏读的是 Kobalte 那个真正的 <input>,名字与说明都要落在它上面,不是根元素上。
describe("开关的可访问名与说明(#1941)", () => {
  const readIds = (attribute: string | null) => (attribute ?? "").split(" ").filter(Boolean).map((id) => text(document.getElementById(id)))

  test("ariaLabel / ariaLabelledBy 落在 <input> 上,根元素不带名字;Checkbox 同形", () => {
    mount(() => [
      ds.Switch({ checked: false, onChange() {}, ariaLabel: "自动保存" }),
      ds.Switch({ checked: false, onChange() {}, ariaLabelledBy: "outer-title" }),
      ds.Checkbox({ checked: true, onChange() {}, ariaLabel: "包含子目录" }),
    ])
    const [byLabel, byReference, checkbox] = [...host.querySelectorAll("input")]
    expect(byLabel!.getAttribute("role")).toBe("switch")
    expect(byLabel!.getAttribute("aria-label")).toBe("自动保存")
    expect(byReference!.getAttribute("aria-labelledby")).toBe("outer-title")
    expect(checkbox!.getAttribute("aria-label")).toBe("包含子目录")
    for (const root of host.querySelectorAll(".ui-choice")) expect(root.hasAttribute("aria-label")).toBe(false)
  })

  test("设置行里没给名字的开关以行标题为名;行说明与禁用原因一起落到 aria-describedby;自带名字的不被行标题覆盖", () => {
    mount(() => [
      ds.SettingRow({
        title: "显示自定义助手",
        description: "在助手选择里列出你创建或导入的助手",
        get control() {
          return ds.Switch({ checked: false, onChange() {}, disabledReason: ds.disabledReason("先登录才能改") })
        },
      }),
      ds.SettingRow({
        title: "更新后显示版本说明",
        description: "每次更新后打开一次",
        get control() {
          return ds.Switch({ checked: true, onChange() {}, ariaLabel: "更新后显示版本说明" })
        },
      }),
    ])
    const [unnamed, named] = [...host.querySelectorAll('input[role="switch"]')]
    expect(readIds(unnamed!.getAttribute("aria-labelledby"))).toEqual(["显示自定义助手"])
    expect(readIds(unnamed!.getAttribute("aria-describedby")).sort()).toEqual(["先登录才能改", "在助手选择里列出你创建或导入的助手"].sort())

    expect(named!.getAttribute("aria-label")).toBe("更新后显示版本说明")
    expect(named!.hasAttribute("aria-labelledby")).toBe(false)
    expect(readIds(named!.getAttribute("aria-describedby"))).toEqual(["每次更新后打开一次"])
  })
})

describe("SchemaForm", () => {
  const schema = {
    type: "object",
    properties: {
      repo: { type: "string", title: "仓库", minLength: 3 },
      email: { type: "string", title: "邮箱", format: "email" },
      limit: { type: "integer", title: "最多条数", minimum: 1, maximum: 100 },
      closed: { type: "boolean", title: "包含已关闭" },
    },
    required: ["repo", "limit"],
  }
  test("必填未填不提交,原因就地显示;改对后提交带类型的值,可选空字段省略", async () => {
    const submitted: unknown[] = []
    mount(() => ds.SchemaForm({ schema, onSubmit: (values: unknown) => void submitted.push(values), onCancel: () => {} }))
    const form = host.querySelector("form")!
    form.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true }))
    await flush()
    expect(submitted).toEqual([])
    expect([...host.querySelectorAll(".ui-error")].map((node) => text(node))).toEqual(["必填", "必填"])
    const inputs = [...host.querySelectorAll("input")] as HTMLInputElement[]
    typeInto(inputs[0], "ab")
    typeInto(inputs[2], "500")
    form.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true }))
    await flush()
    expect(submitted).toEqual([])
    expect([...host.querySelectorAll(".ui-error")].map((node) => text(node))).toEqual(["至少 3 个字符", "不能大于 100"])
    typeInto(inputs[0], "jinjunnn/codepuppy")
    typeInto(inputs[2], "50")
    form.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true }))
    await flush()
    expect(submitted).toEqual([{ repo: "jinjunnn/codepuppy", limit: 50, closed: false }])
  })
  test("多选(type: array):勾选框组,必填未选不提交,勾选后按选项顺序提交数组(R1:曾整份拒绝)", async () => {
    const submitted: unknown[] = []
    mount(() =>
      ds.SchemaForm({
        schema: { type: "object", properties: { labels: { type: "array", title: "标签", items: { enum: ["bug", "p0", "frontend"] }, maxItems: 2 } }, required: ["labels"] },
        onSubmit: (values: unknown) => void submitted.push(values),
        onCancel: () => {},
      }),
    )
    const form = host.querySelector("form")!
    const group = host.querySelector(".ui-check-group[role='group']")!
    expect(text(document.getElementById(group.getAttribute("aria-labelledby") ?? ""))).toBe("标签*")
    form.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true }))
    await flush()
    expect(submitted).toEqual([])
    expect(text(host.querySelector(".ui-error"))).toBe("必填")
    const boxes = [...group.querySelectorAll("input[type='checkbox']")] as HTMLInputElement[]
    expect(boxes.length).toBe(3)
    // 用户点勾选框:原生 click 翻转 checked,随后浏览器派发 change(happy-dom 不自动派发,这里补上)。
    for (const box of [boxes[2]!, boxes[0]!]) {
      click(box)
      box.dispatchEvent(new Event("change", { bubbles: true }))
    }
    form.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true }))
    await flush()
    expect(submitted).toEqual([{ labels: ["bug", "frontend"] }])
  })
  test("不支持的定义:说明原因,只剩取消可点", () => {
    let cancelled = 0
    mount(() => ds.SchemaForm({ schema: { type: "object", properties: { file: { type: "object" } } }, onSubmit: () => {}, onCancel: () => cancelled++ }))
    expect(text(host.querySelector("[role='alert']"))).toContain("不受支持")
    expect(host.querySelector("form")).toBeNull()
    click(host.querySelector("button"))
    expect(cancelled).toBe(1)
  })
})

describe("DataTable", () => {
  const columns = [
    { key: "name", label: "名称", sortable: true },
    { key: "tokens", label: "用量", align: "right" as const, sortable: true },
  ]
  const rows = [
    { name: "乙", tokens: 300 },
    { name: "甲", tokens: 1200 },
    { name: "丙", tokens: null },
  ]
  test("点表头:升序 → 降序 → 恢复;数字列右对齐;空值始终在最后", () => {
    mount(() => ds.DataTable({ label: "用量明细", columns, rows, rowKey: (row: { name: string }) => row.name }))
    const order = () => [...host.querySelectorAll("tbody tr")].map((tr) => text(tr.querySelector("td")))
    const header = () => host.querySelectorAll("th")[1]!
    expect(order()).toEqual(["乙", "甲", "丙"])
    click(header().querySelector("button"))
    expect(header().getAttribute("aria-sort")).toBe("ascending")
    expect(order()).toEqual(["乙", "甲", "丙"])
    click(header().querySelector("button"))
    expect(header().getAttribute("aria-sort")).toBe("descending")
    expect(order()).toEqual(["甲", "乙", "丙"])
    click(header().querySelector("button"))
    expect(header().getAttribute("aria-sort")).toBe("none")
    expect(host.querySelector("tbody td.n")).not.toBeNull()
  })
  test("导出 CSV:带 BOM 的文件内容与文件名交给调用方", () => {
    const exported: Array<[string, string]> = []
    mount(() => ds.DataTable({ label: "用量明细", columns, rows, rowKey: (row: { name: string }) => row.name, onExportCsv: (content: string, name: string) => exported.push([content, name]) }))
    click(host.querySelector("button[aria-label='导出 CSV']"))
    expect(exported[0]![1]).toBe("用量明细.csv")
    expect(exported[0]![0]).toBe("﻿名称,用量\r\n乙,300\r\n甲,1200\r\n丙,")
  })
})

// #2000 UX-16:录快捷键时按住修饰键先显示出来;按到不能用的键说一声;冲突提示离开后还在,下一次录制才清。
describe("ShortcutRecorder(UX-16)", () => {
  test("#2000 按住修饰键显示键帽;死键 / 输入法组合说不能用;冲突提示失焦后仍在,改成功才走", async () => {
    const changes: Array<string | undefined> = []
    mount(() => ds.ShortcutRecorder({ label: "停止回答", value: "Mod+.", mac: true, bindings: [{ combo: "Mod+K", label: "搜索" }], onChange: (combo) => changes.push(combo) }))
    const box = host.querySelector<HTMLElement>(".ui-shortcut")!
    const press = (key: string, mods: Partial<KeyboardEventInit> = {}) => box.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true, ...mods }))
    click(box)
    await flush()
    press("Meta", { metaKey: true })
    press("Shift", { metaKey: true, shiftKey: true })
    await flush()
    expect([...box.querySelectorAll(".rec .ui-kbd")].map((node) => text(node))).toEqual(["⌘", "⇧", "…"])
    press("Dead", { altKey: true })
    await flush()
    expect(text(box.querySelector(".rec"))).toBe("这个键不能用,换一个")
    expect(changes).toEqual([])
    press("k", { metaKey: true })
    await flush()
    expect(text(box.querySelector(".rec"))).toBe("已被「搜索」使用")
    box.dispatchEvent(new FocusEvent("blur"))
    await flush()
    expect(box.classList.contains("is-recording")).toBe(false)
    expect(text(box.querySelector("[data-shortcut-notice]"))).toBe("没改:已被「搜索」使用")
    click(box)
    await flush()
    expect(box.querySelector("[data-shortcut-notice]")).toBeNull()
    press("j", { metaKey: true })
    await flush()
    expect(changes).toEqual(["Mod+J"])
    expect(box.classList.contains("is-conflict")).toBe(false)
    // macOS 上 ⌥E 是死键,但它有键位:录成 Alt+E,不说「不能用」。
    click(box)
    await flush()
    press("Dead", { altKey: true, code: "KeyE" })
    await flush()
    expect(changes).toEqual(["Mod+J", "Alt+E"])
  })
})

// #2000 UX-08:设计系统的 Dialog / AlertDialog / Sheet 开着就报「强模态在场」,右栏的原生预览据此让开(它不在 DOM 里,压不住)。
describe("强模态在场(UX-08)", () => {
  test("#2000 Dialog / AlertDialog / Sheet 开着时在场,关上或卸掉就撤回", async () => {
    const presence = await import("../src/renderer/design-system/modal-presence")
    for (const kind of ["Dialog", "AlertDialog", "Sheet"] as const) {
      const [open, setOpen] = createSignal(false)
      const view = () => {
        // 展开运算会把 getter 读死;每种各写一份带 getter 的 props。
        if (kind === "Dialog") return ds.Dialog({ get open() { return open() }, onOpenChange: setOpen, title: kind, children: "正文" })
        if (kind === "AlertDialog") return ds.AlertDialog({ get open() { return open() }, onOpenChange: setOpen, title: kind, description: "说明", confirmLabel: "确定", onConfirm: () => {} })
        return ds.Sheet({ get open() { return open() }, onOpenChange: setOpen, title: kind, children: "正文" })
      }
      mount(view)
      expect({ kind, present: presence.modalPresent() }).toEqual({ kind, present: false })
      setOpen(true)
      await flush()
      expect({ kind, present: presence.modalPresent() }).toEqual({ kind, present: true })
      setOpen(false)
      await flush()
      expect({ kind, present: presence.modalPresent() }).toEqual({ kind, present: false })
      setOpen(true)
      await flush()
      dispose?.()
      dispose = undefined
      expect({ kind, present: presence.modalPresent() }).toEqual({ kind, present: false })
    }
  })
})

describe("Chart", () => {
  test("柱状图:每个类目每个序列一根柱,颜色只引用图表令牌;读屏有标题与数据表", () => {
    mount(() => ds.Chart({ type: "bar", title: "近 7 天用量", labels: ["一", "二", "三"], series: [{ name: "输入", values: [3, 5, 2] }, { name: "输出", values: [1, 2, 4] }] }))
    const svg = host.querySelector("svg.ui-chart")!
    expect(svg.getAttribute("role")).toBe("img")
    expect(svg.getAttribute("aria-label")).toBe("近 7 天用量")
    const bars = [...svg.querySelectorAll("rect.bar")]
    expect(bars.length).toBe(6)
    expect(new Set(bars.map((bar) => bar.getAttribute("fill")))).toEqual(new Set(["var(--a-chart-1)", "var(--a-chart-2)"]))
    expect(text(host.querySelector("table.ui-sr"))).toContain("近 7 天用量")
    expect([...host.querySelectorAll("table.ui-sr tbody tr")].length).toBe(3)
  })
  // #2000:大数刻度写「万 / 亿」,左侧留白按最长的刻度字定(以前固定 44,「1,000,000」压进图里);悬停一个类目写出读数。
  test("#2000 纵轴:大数写万 / 亿,留白够放最长刻度;悬停一根柱写出它的读数", () => {
    mount(() => ds.Chart({ type: "bar", title: "用量", labels: ["一", "二", "三"], series: [{ name: "用量", values: [320_000, 1_250_000, 80_000] }] }))
    const svg = host.querySelector("svg.ui-chart")!
    const ticks = [...svg.querySelectorAll("text.axis")].map((node) => text(node))
    expect(ticks).toEqual(["0", "50 万", "100 万", "150 万"])
    const gridStart = Number(svg.querySelector("line.grid")!.getAttribute("x1"))
    const tickRight = Number(svg.querySelector("text.axis")!.getAttribute("x"))
    // 最长的「150 万」(10.5px:三个数字 + 空格 + 一个汉字 ≈ 35.7)放得下,右端离网格线 8。
    expect(gridStart - tickRight).toBe(8)
    expect(tickRight).toBeGreaterThanOrEqual(36)
    expect(svg.querySelector("[data-chart-readout]")).toBeNull()
    svg.querySelectorAll("rect.hit")[1]!.dispatchEvent(new Event("pointerenter"))
    expect(text(svg.querySelector("[data-chart-readout]"))).toBe("1,250,000")
    expect(svg.querySelectorAll("rect.bar.dim").length).toBe(2)
  })
  test("环形图:零值不画扇区,中心显示合计", () => {
    mount(() => ds.Chart({ type: "donut", labels: ["甲", "乙", "丙"], series: [{ name: "占比", values: [2, 0, 6] }], unit: "元" }))
    const paths = [...host.querySelectorAll("svg.ui-chart path")].filter((path) => path.getAttribute("d"))
    expect(paths.length).toBe(2)
    expect(text(host.querySelector("svg.ui-chart text.val"))).toBe("8元")
  })
})

describe("QueuedInputsBar 与 ApprovalDockCard", () => {
  // #1994 design §4.6 / 样张 #queue-single-dropdown:没有说明头;每行只有一个常显的「⋯」(立即发送 / 退回编辑 / 移除);≥2 条才有计数与「清空」。
  test("#1994 排队栏:1 条无顶栏、每行一个「⋯」三项;2 条有计数与清空;steer 行显示正在插入;在途行只禁本行", async () => {
    const calls: string[] = []
    const [items, setItems] = createSignal<Array<{ id: string; text: string; delivery?: "queue" | "steer" }>>([{ id: "a", text: "再补一张图" }])
    const [pending, setPending] = createSignal<ReadonlySet<string>>(new Set())
    mount(() =>
      ds.QueuedInputsBar({
        get items() {
          return items()
        },
        get pending() {
          return pending()
        },
        onAction: (id: string, action: string) => calls.push(`${action}:${id}`),
        onClear: () => calls.push("clear"),
      }),
    )
    const press = (node: Element | null | undefined) => {
      node!.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, cancelable: true, button: 0, pointerType: "mouse" }))
      node!.dispatchEvent(new PointerEvent("pointerup", { bubbles: true, cancelable: true, button: 0, pointerType: "mouse" }))
      click(node)
    }
    const openMenu = async (row: Element) => {
      press(row.querySelector("[aria-label='排队消息操作']"))
      await flush(10)
      // happy-dom 没有动画事件,关掉的 Kobalte 菜单带 data-closed 留在 DOM 里;只看打开着的那一个。
      return [...document.querySelectorAll("[role='menu']:not([data-closed]) [role='menuitem']")]
    }
    const rows = () => [...host.querySelectorAll(".ui-queue-i")]

    expect(host.querySelector(".ui-queue-h")).toBeNull()
    expect(text(host.querySelector(".ui-queue"))).not.toContain("依次发送")
    expect(rows()[0]!.querySelectorAll("button").length).toBe(1)
    let menu = await openMenu(rows()[0]!)
    expect(menu.map((item) => text(item))).toEqual(["立即发送", "退回编辑", "移除"])
    press(menu[1])
    await flush(10)
    expect(calls).toEqual(["take-back:a"])

    setItems([
      { id: "a", text: "再补一张图", delivery: "steer" },
      { id: "b", text: "换成英文", delivery: "queue" },
    ])
    expect(host.querySelector(".ui-queue-h [aria-label='排队 2 条']")).not.toBeNull()
    expect(rows()[0]!.classList.contains("is-steer")).toBe(true)
    expect(text(rows()[0]!.querySelector(".ui-status"))).toBe("正在插入")
    expect(rows()[1]!.querySelector(".ui-status")).toBeNull()
    click([...host.querySelectorAll(".ui-queue-h button")].find((button) => text(button) === "清空"))
    menu = await openMenu(rows()[1]!)
    press(menu[0])
    await flush(10)
    expect(calls).toEqual(["take-back:a", "clear", "send-now:b"])

    setPending(new Set(["a"]))
    menu = await openMenu(rows()[0]!)
    expect(menu.every((item) => item.getAttribute("aria-disabled") === "true" || item.hasAttribute("data-disabled"))).toBe(true)
    document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }))
    await flush(10)
    menu = await openMenu(rows()[1]!)
    expect(menu.some((item) => item.getAttribute("aria-disabled") === "true" || item.hasAttribute("data-disabled"))).toBe(false)
    press(menu[2])
    await flush(10)
    expect(calls.at(-1)).toBe("remove:b")

    setItems([])
    expect(host.querySelector(".ui-queue")).toBeNull()
  })
  test("审批停靠卡不阻断:没有遮罩、不抢焦点,右下三键 拒绝 / 允许一次 / 始终允许 各自回传", () => {
    const decisions: string[] = []
    mount(() => ds.ApprovalDockCard({ title: "运行命令", risk: "mid", onDecide: (decision: string) => decisions.push(decision), children: "pnpm add -D x" }))
    expect(document.querySelector(".ui-scrim")).toBeNull()
    expect(document.activeElement === document.body || document.activeElement === null).toBe(true)
    expect(text(host.querySelector(".ui-risk"))).toBe("中风险")
    // #1994 DESIGN §4.5.2(owner 2026-12-07 定序):从左到右 拒绝 ghost / 允许一次 primary / 始终允许 secondary,同在靠右的底栏里。
    const buttons = [...host.querySelectorAll<HTMLButtonElement>(".ui-approval-f.end button")]
    expect(buttons.map((b) => text(b))).toEqual(["拒绝", "允许一次", "始终允许"])
    expect(buttons.map((b) => ["ghost", "primary", "secondary"].find((variant) => b.className.includes(`ui-btn--${variant}`)))).toEqual(["ghost", "primary", "secondary"])
    for (const button of buttons) click(button)
    expect(decisions).toEqual(["deny", "allow_once", "allow_always"])
  })
  test("#1994 每次都要问的操作只有两键,不画禁用的第三键;三键底栏标准宽度不换行,只在 <360px 换行兜底", async () => {
    const decisions: string[] = []
    mount(() => ds.ApprovalDockCard({ title: "使用工具", allowAlways: false, onDecide: (decision: string) => decisions.push(decision), children: "search_pages" }))
    expect([...host.querySelectorAll(".ui-approval-f button")].map((b) => text(b))).toEqual(["拒绝", "允许一次"])
    expect(host.querySelector("[aria-disabled='true']")).toBeNull()
    const css = await Bun.file(new URL("../src/renderer/design-system/components.css", import.meta.url)).text()
    expect(css).toMatch(/\.ui-approval-f\.end \{[^}]*justify-content: flex-end;[^}]*flex-wrap: nowrap;/)
    expect(css).toMatch(/@media \(max-width: 359px\) \{ \.ui-approval-f\.end \{ flex-wrap: wrap; \} \}/)
    expect(css).toMatch(/\.ui-approval \{ box-sizing: border-box; min-width: 0;/)
    expect(css).toMatch(/\.ui-target \.ui-cmd \{[^}]*min-width: 0;[^}]*overflow-wrap: anywhere;/)
  })
})

describe("AttachmentChip", () => {
  test("#1958 onSelect 让标签主体成为键盘可达的按钮,叉号仍只移除;没有 onSelect 时主体不是按钮", () => {
    const calls: string[] = []
    mount(() => [
      ds.AttachmentChip({ name: 'file.ts:42 · "改成可配置"', icon: "message", size: "旧版本", onSelect: () => calls.push("select"), onRemove: () => calls.push("remove") }),
      ds.AttachmentChip({ name: "report.pdf", size: "1.2 MB", onRemove: () => calls.push("remove-plain") }),
    ])
    const [selectable, plain] = [...host.querySelectorAll(".ui-chip")]
    const main = selectable!.querySelector("button.chip-main") as HTMLButtonElement
    expect(text(main.querySelector(".ui-ellipsis"))).toBe('file.ts:42 · "改成可配置"')
    expect(text(main.querySelector(".sz"))).toBe("旧版本")
    expect(main.getAttribute("type")).toBe("button")
    main.focus()
    expect(document.activeElement).toBe(main)
    click(main)
    click(selectable!.querySelector("button.x"))
    expect(calls).toEqual(["select", "remove"])
    expect(selectable!.querySelectorAll("button")).toHaveLength(2)
    expect(plain!.querySelector("button.chip-main")).toBeNull()
    expect(plain!.querySelectorAll("button")).toHaveLength(1)
  })
})
