import { transformAsync } from "@babel/core"
import presetTypescript from "@babel/preset-typescript"
import { GlobalRegistrator } from "@happy-dom/global-registrator"
import { afterAll, afterEach, beforeEach, describe, expect, jest, mock, test } from "bun:test"
import presetSolid from "babel-preset-solid"

GlobalRegistrator.register()
const solid = await import("solid-js/dist/solid.js")
mock.module("solid-js", () => solid)
const solidWeb = await import("solid-js/web/dist/web.js")
mock.module("solid-js/web", () => solidWeb)

Bun.plugin({
  name: "session-workspace-component-test",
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

const runtime = await import("../src/renderer/codepuppy-ui/session-workspace/session-workspace-test-runtime")
const rightPanel = await import("../src/renderer/codepuppy-ui/session-workspace/right-panel-state")
const terminalPanelModule = await import("../src/renderer/codepuppy-ui/session-rail/terminal/terminal-rail-panel")
const { SessionElicitationCard } = await import("../src/renderer/codepuppy-ui/session-workspace/session-elicitation-card")
import type { ElicitationField, McpElicitationReply } from "../src/engine-adapter/contract/elicitation"
const disposers: Array<() => void> = []

beforeEach(() => {
  runtime.resetSessionWorkspaceSnapshot()
  localStorage.clear()
  document.body.replaceChildren()
})

afterEach(() => {
  // #905:崩溃探针是模块级全局信号,任一用例断言失败于复位前抛出都会漏到下一条用例。
  window.__codepuppyCrashProbe?.(null)
  disposers
    .splice(0)
    .reverse()
    .forEach((dispose) => dispose())
})

afterAll(() => GlobalRegistrator.unregister())

async function flush() {
  await Promise.resolve()
  await Promise.resolve()
}

function mount() {
  const host = document.createElement("div")
  document.body.append(host)
  disposers.push(solidWeb.render(() => runtime.SessionWorkspaceHarness(), host))
  return host
}

function mountWorkspaceRail() {
  const host = document.createElement("div")
  document.body.append(host)
  disposers.push(solidWeb.render(() => runtime.WorkspaceRightPanelHarness(), host))
  return host
}

const railTabs = (host: HTMLElement) =>
  [...host.querySelectorAll<HTMLElement>("[data-codepuppy-session-rail-tab]")].map((tab) => ({
    kind: tab.getAttribute("data-codepuppy-session-rail-tab"),
    label: tab.textContent,
  }))

function mountQuestion() {
  const host = document.createElement("div")
  document.body.append(host)
  disposers.push(solidWeb.render(() => runtime.SessionQuestionHarness(), host))
  return host
}

function mountPartial(panels: Parameters<typeof runtime.SessionWorkspacePartialHarness>[0]["panels"]) {
  const host = document.createElement("div")
  document.body.append(host)
  disposers.push(solidWeb.render(() => runtime.SessionWorkspacePartialHarness({ panels }), host))
  return host
}

function pointer(type: string, clientX: number) {
  return new MouseEvent(type, { bubbles: true, cancelable: true, clientX })
}

describe("REQ-125 session workspace real Solid mount", () => {
  test("mounts one topbar with timeline, composer dock, and right-rail hosts", async () => {
    const host = mount()
    await flush()

    expect(host.querySelectorAll("[data-codepuppy-session-workspace]")).toHaveLength(1)
    expect(host.querySelectorAll("[data-codepuppy-session-workspace-topbar]")).toHaveLength(1)
    // #574 单一顶栏:会话工作区全 DOM 恰一个 header,且它就是拖拽条(topbar 标记落在
    // header 元素本身,session-workspace.css 以此承接 app-region: drag)。
    expect(document.querySelectorAll("header")).toHaveLength(1)
    expect(host.querySelector("header")!.hasAttribute("data-codepuppy-session-workspace-topbar")).toBe(true)
    expect(host.querySelector("[data-codepuppy-session-timeline-host]")).not.toBeNull()
    expect(host.querySelector("[data-codepuppy-session-composer-dock]")).not.toBeNull()
    expect(host.querySelector("[data-codepuppy-session-composer-host]")).not.toBeNull()
    // REQ-125 C7 直挂:composer 内容渲染在停靠位子树内(无 Portal 逃逸,body 下无游离节点)。
    const composerStub = host.querySelector("[data-codepuppy-session-composer-stub]")
    expect(composerStub).not.toBeNull()
    expect(composerStub!.closest("[data-codepuppy-session-composer-host]")).not.toBeNull()
    expect(document.querySelectorAll("[data-codepuppy-session-composer-stub]")).toHaveLength(1)
    expect(host.querySelector("[data-codepuppy-session-rail-host]")?.getAttribute("data-codepuppy-session-rail-panel")).toBe(
      "review",
    )
    expect(host.querySelector("[data-component]")).toBeNull()
  })

  test("terminal and rail controls only switch the placeholder host", async () => {
    const host = mount()
    await flush()
    const buttons = host.querySelectorAll<HTMLButtonElement>(".a-swk-panel-button")

    buttons[0]!.click()
    await flush()
    expect(buttons[0]!.getAttribute("aria-pressed")).toBe("true")
    expect(host.querySelector("[data-codepuppy-session-rail-panel='terminal']")).not.toBeNull()

    buttons[1]!.click()
    await flush()
    expect(host.querySelector("[data-codepuppy-session-rail-host]")).toBeNull()
    expect(buttons[1]!.getAttribute("aria-expanded")).toBe("false")

    buttons[1]!.click()
    await flush()
    expect(host.querySelector("[data-codepuppy-session-rail-panel='terminal']")).not.toBeNull()
  })

  test("terminal panel open/close hands focus through the channel (#554, upstream toggle semantics)", async () => {
    const host = mount()
    await flush()
    const buttons = host.querySelectorAll<HTMLButtonElement>(".a-swk-panel-button")

    // 初始(review 面板)不得触碰终端焦点。
    expect(runtime.terminalChannelCalls).toEqual([])

    // 终端面板从关到开:对当前激活实例发聚焦请求。
    buttons[0]!.click()
    await flush()
    expect(runtime.terminalChannelCalls).toEqual(["requestFocus:pty_1"])

    // 从开到关:撤销未消费的请求。
    buttons[0]!.click()
    await flush()
    expect(runtime.terminalChannelCalls).toEqual(["requestFocus:pty_1", "cancelFocus"])

    // 经右栏总开关重开(lastPanel = terminal):同样走请求端。
    buttons[1]!.click()
    await flush()
    expect(host.querySelector("[data-codepuppy-session-rail-panel='terminal']")).not.toBeNull()
    expect(runtime.terminalChannelCalls).toEqual(["requestFocus:pty_1", "cancelFocus", "requestFocus:pty_1"])
  })

  // desktop-ui-refresh BR-05 / AC-02(右栏部分):首页右栏只有文件与终端,对话里四页齐全。
  test("conversation rail has all four pages in order: 审查 / 文件 / 终端 / 产物", async () => {
    const host = mount()
    await flush()
    expect(railTabs(host)).toEqual([
      { kind: "review", label: "审查" },
      { kind: "files", label: "文件" },
      { kind: "terminal", label: "终端" },
      { kind: "artifacts", label: "产物" },
    ])
  })

  test("home rail (workspace panel) has exactly 文件 / 终端, even when review and artifacts renderers exist", async () => {
    const host = mountWorkspaceRail()
    await flush()
    expect(railTabs(host)).toEqual([
      { kind: "files", label: "文件" },
      { kind: "terminal", label: "终端" },
    ])
    expect(host.querySelector("[data-codepuppy-session-rail-tab='review']")).toBeNull()
    expect(host.querySelector("[data-codepuppy-session-rail-tab='artifacts']")).toBeNull()
    expect(host.querySelector("[data-codepuppy-session-rail-panel='files']")).not.toBeNull()
    // 点「终端」页签:终端内置面板接上(文件之外的另一页)。
    host.querySelector<HTMLButtonElement>("[data-codepuppy-session-rail-tab='terminal']")!.click()
    await flush()
    expect(host.querySelector("[data-codepuppy-session-rail-panel='terminal']")).not.toBeNull()
    expect(host.querySelector("[data-codepuppy-terminal-panel]")).not.toBeNull()
    expect(host.querySelector("[data-harness-panel='review']")).toBeNull()
  })

  test("the rail open state is one app-wide signal: default closed; the top-right toggle seam opens and closes both rails", async () => {
    rightPanel.setRightPanelOpen(false)
    const home = mountWorkspaceRail()
    const session = mount()
    await flush()
    // 默认收起(冻结稿 #home / #session 的默认态):两处都没有右栏。
    expect(home.querySelector("[data-codepuppy-session-rail-host]")).toBeNull()
    expect(session.querySelector("[data-codepuppy-session-rail-host]")).toBeNull()
    expect(session.querySelectorAll<HTMLButtonElement>(".a-swk-panel-button")[1]!.getAttribute("aria-expanded")).toBe("false")

    // 顶栏右侧开关只调 toggleRightPanel() —— 不碰右栏内部任何东西。
    rightPanel.toggleRightPanel()
    await flush()
    expect(home.querySelector("[data-codepuppy-session-rail-host]")).not.toBeNull()
    expect(session.querySelector("[data-codepuppy-session-rail-host]")).not.toBeNull()
    expect(session.querySelectorAll<HTMLButtonElement>(".a-swk-panel-button")[1]!.getAttribute("aria-expanded")).toBe("true")

    rightPanel.toggleRightPanel()
    await flush()
    expect(home.querySelector("[data-codepuppy-session-rail-host]")).toBeNull()
    expect(session.querySelector("[data-codepuppy-session-rail-host]")).toBeNull()
  })

  test("the terminal focus handoff also follows a toggle that did not come from the rail itself", async () => {
    const host = mount()
    await flush()
    host.querySelector<HTMLButtonElement>("[data-codepuppy-session-rail-tab='terminal']")!.click()
    await flush()
    expect(runtime.terminalChannelCalls).toEqual(["requestFocus:pty_1"])
    rightPanel.setRightPanelOpen(false)
    await flush()
    expect(runtime.terminalChannelCalls).toEqual(["requestFocus:pty_1", "cancelFocus"])
    rightPanel.setRightPanelOpen(true)
    await flush()
    expect(runtime.terminalChannelCalls).toEqual(["requestFocus:pty_1", "cancelFocus", "requestFocus:pty_1"])
  })

  // `#1588` AC4(批准稿 #conv-header):状态读时间线同一个等待信号 —— 等你批准 / 等你回答 / 正在重试 / 正在生成;
  // 空闲不显示。期望文案是批准稿文案表的独立字面量。
  test("topbar status follows the timeline wait signal; idle renders no status", async () => {
    const host = mount()
    await flush()
    const status = () => host.querySelector<HTMLElement>("[data-codepuppy-session-status]")
    const running = (retrying?: true) =>
      runtime.setSessionWorkspaceSnapshot({
        identity: { serverKey: "sidecar", directory: "/tmp/workspace", sessionID: "ses_running" },
        project: "workspace",
        title: "整理架构说明",
        activity: "running",
        ...(retrying ? { retrying } : {}),
      })

    expect(status()).toBeNull()
    expect(host.querySelector("[data-codepuppy-session-workspace-topbar]")!.textContent).not.toContain("空闲")
    // 空闲时等待信号残留也不说(与时间线一致:只有活跃回合才「在等你」)。
    runtime.setSessionWorkspaceTurnWait({ kind: "approval" })
    await flush()
    expect(status()).toBeNull()

    running()
    runtime.setSessionWorkspaceTurnWait(undefined)
    await flush()
    expect({ kind: status()!.dataset.codepuppySessionStatus, text: status()!.textContent }).toEqual({ kind: "running", text: "正在生成" })

    expect(status()!.classList.contains("a-swk-status--running")).toBe(true)

    runtime.setSessionWorkspaceTurnWait({ kind: "approval" })
    await flush()
    expect({ kind: status()!.dataset.codepuppySessionStatus, text: status()!.textContent }).toEqual({ kind: "approval", text: "等你批准" })
    // 批准稿 #conv-header:「等你」态是警示色(不是生成中的强调色)。
    expect([...status()!.classList].filter((name) => name.startsWith("a-swk-status--"))).toEqual(["a-swk-status--wait"])

    runtime.setSessionWorkspaceTurnWait({ kind: "question" })
    await flush()
    expect({ kind: status()!.dataset.codepuppySessionStatus, text: status()!.textContent }).toEqual({ kind: "question", text: "等你回答" })

    runtime.setSessionWorkspaceTurnWait(undefined)
    running(true)
    await flush()
    expect({ kind: status()!.dataset.codepuppySessionStatus, text: status()!.textContent }).toEqual({ kind: "retry", text: "正在重试" })
    expect(status()!.getAttribute("role")).toBe("status")
  })

  test("breadcrumb shows the project name, and no legacy α glyph when the project name is missing", async () => {
    const host = mount()
    await flush()
    const project = () => host.querySelector<HTMLElement>(".a-swk-project-label")!
    expect(project().textContent).toMatch(/^workspace/i)

    runtime.setSessionWorkspaceSnapshot({
      identity: { serverKey: "sidecar", directory: "/tmp/workspace", sessionID: "ses_idle" },
      project: "",
      title: "整理架构说明",
      activity: "idle",
    })
    await flush()
    expect(host.querySelector("[data-codepuppy-session-workspace-topbar]")!.textContent).not.toContain("α")
  })

  test("tabs fail closed while a lane has not landed its renderer; terminal has a built-in fallback", async () => {
    const host = mountPartial({ review: () => "review-only" })
    await flush()

    const tab = (kind: string) => host.querySelector<HTMLButtonElement>(`[data-codepuppy-session-rail-tab='${kind}']`)!
    expect(tab("review").disabled).toBe(false)
    expect(tab("files").disabled).toBe(true)
    expect(tab("artifacts").disabled).toBe(true)
    // Terminal is never a dead tab: the shell carries the built-in C550 panel as fallback.
    expect(tab("terminal").disabled).toBe(false)
    const topbarButtons = host.querySelectorAll<HTMLButtonElement>(".a-swk-panel-button")
    expect(topbarButtons[0]!.disabled).toBe(false)

    tab("artifacts").click()
    await flush()
    expect(host.querySelector("[data-codepuppy-session-rail-host]")?.getAttribute("data-codepuppy-session-rail-panel")).toBe(
      "review",
    )

    tab("terminal").click()
    await flush()
    const terminalHost = host.querySelector("[data-codepuppy-session-rail-panel-host='terminal']")
    expect(terminalHost).not.toBeNull()
    expect(terminalHost!.querySelector("[data-codepuppy-terminal-panel]")).not.toBeNull()
  })

  test("review badge and terminal dot follow the rail meta channels, fail-closed by default", async () => {
    const host = mount()
    await flush()
    const reviewTab = host.querySelector<HTMLButtonElement>("[data-codepuppy-session-rail-tab='review']")!
    const terminalTab = host.querySelector<HTMLButtonElement>("[data-codepuppy-session-rail-tab='terminal']")!

    expect(reviewTab.querySelector("[data-codepuppy-session-review-count]")).toBeNull()
    expect(terminalTab.querySelector("[data-codepuppy-session-terminal-dot]")).toBeNull()

    runtime.setSessionWorkspaceReviewCount(3)
    runtime.setSessionWorkspaceTerminalRunning(true)
    await flush()
    expect(reviewTab.querySelector("[data-codepuppy-session-review-count]")!.textContent).toBe("3")
    expect(terminalTab.querySelector("[data-codepuppy-session-terminal-dot]")).not.toBeNull()

    runtime.setSessionWorkspaceReviewCount(0)
    runtime.setSessionWorkspaceTerminalRunning(false)
    await flush()
    expect(reviewTab.querySelector("[data-codepuppy-session-review-count]")).toBeNull()
    expect(terminalTab.querySelector("[data-codepuppy-session-terminal-dot]")).toBeNull()
  })

  test("terminal dot aggregates the publisher registry; concurrent panels never clobber each other", async () => {
    // No railMeta at all — the shell must fall back to the panel-published projection.
    const host = mountPartial({ review: () => "review-only" })
    await flush()
    const dot = () =>
      host.querySelector("[data-codepuppy-session-rail-tab='terminal'] [data-codepuppy-session-terminal-dot]")
    expect(dot()).toBeNull()

    // Two real terminal panels publish concurrently (every renderer path mounts this same
    // component): A has a running instance, B is idle.
    const channelFor = (running: boolean) => ({
      identity: { serverKey: "sidecar", directory: "/tmp/workspace", sessionID: "ses_idle" },
      ready: () => true,
      instances: () => [{ id: "pty_1", title: "终端 1", running }],
      activeID: () => "pty_1",
      open() {},
      close() {},
      create() {},
      footStatus: () => ({ running }),
      EngineOutput: () => null,
    })
    const mountPanel = (running: boolean) => {
      const panelHost = document.createElement("div")
      document.body.append(panelHost)
      const dispose = solidWeb.render(
        () => terminalPanelModule.TerminalRailPanel({ channel: channelFor(running), accepts: () => true } as never),
        panelHost,
      )
      return () => {
        dispose()
        panelHost.remove()
      }
    }

    const disposeA = mountPanel(true)
    const disposeB = mountPanel(false)
    await flush()
    // A(true) + B(false) → any = true; B's later idle publish must not clobber A.
    expect(dot()).not.toBeNull()

    // Unregistering B (idle) changes nothing.
    disposeB()
    await flush()
    expect(dot()).not.toBeNull()

    // Unregistering A removes the only running entry — projection drops to false.
    disposeA()
    await flush()
    expect(dot()).toBeNull()
  })

  // REQ-140 (docs/design/2026-08-28-req140-rail-width): floor 320, no fixed ceiling, effective
  // ceiling = workspace − 480. Every number below is an approved-value instance, never a
  // production constant — the retired contract's assertions passed for any ceiling at all.
  test("width grip drags past the retired 560 ceiling, up to workspace - 480", async () => {
    const host = mount()
    await flush()
    const root = () => host.querySelector<HTMLElement>("[data-codepuppy-session-workspace]")!
    const rail = () => host.querySelector<HTMLElement>("[data-codepuppy-session-rail-host]")!
    const grip = () => host.querySelector<HTMLElement>(".a-swk-rail-grip")!
    // Production measures `.a-swk-root`'s clientWidth on mount and on window resize; happy-dom
    // has no layout engine, so the case states the width the same way a real resize delivers it.
    const setWorkspace = async (width: number) => {
      Object.defineProperty(root(), "clientWidth", { value: width, configurable: true })
      window.dispatchEvent(new Event("resize"))
      await flush()
    }

    await setWorkspace(1200)
    expect(rail().style.width).toBe("400px")
    expect(grip().getAttribute("aria-valuenow")).toBe("400")
    expect(grip().getAttribute("aria-valuemin")).toBe("320")
    expect(grip().getAttribute("aria-valuemax")).toBe("720")

    grip().dispatchEvent(pointer("pointerdown", 1000))
    window.dispatchEvent(pointer("pointermove", 940))
    await flush()
    expect(rail().style.width).toBe("460px")
    // Straight past 560 — the drag only stops where the session column's 480px begins.
    window.dispatchEvent(pointer("pointermove", 200))
    await flush()
    expect(rail().style.width).toBe("720px")
    window.dispatchEvent(pointer("pointerup", 200))
    await flush()
    expect(JSON.parse(localStorage.getItem("codepuppy-session-rail-widths-v1")!)).toEqual({ review: 720 })

    // Keyboard shares the same ceiling: widening at the ceiling is a no-op.
    grip().dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowLeft", bubbles: true, cancelable: true }))
    await flush()
    expect(rail().style.width).toBe("720px")
  })

  test("a narrowing window converges the display but never rewrites the remembered width", async () => {
    const host = mount()
    await flush()
    const root = () => host.querySelector<HTMLElement>("[data-codepuppy-session-workspace]")!
    const rail = () => host.querySelector<HTMLElement>("[data-codepuppy-session-rail-host]")!
    const grip = () => host.querySelector<HTMLElement>(".a-swk-rail-grip")!
    const setWorkspace = async (width: number) => {
      Object.defineProperty(root(), "clientWidth", { value: width, configurable: true })
      window.dispatchEvent(new Event("resize"))
      await flush()
    }

    await setWorkspace(1200)
    grip().dispatchEvent(pointer("pointerdown", 1000))
    window.dispatchEvent(pointer("pointermove", 200))
    window.dispatchEvent(pointer("pointerup", 200))
    await flush()
    expect(rail().style.width).toBe("720px")

    // Workspace below 320+480: the rail's floor wins and the session column takes the remainder.
    await setWorkspace(760)
    expect(rail().style.width).toBe("320px")
    expect(grip().getAttribute("aria-valuemax")).toBe("320")
    expect(JSON.parse(localStorage.getItem("codepuppy-session-rail-widths-v1")!)).toEqual({ review: 720 })

    // Widening restores what the user chose — the memory was never touched.
    await setWorkspace(1500)
    expect(rail().style.width).toBe("720px")
    expect(grip().getAttribute("aria-valuemax")).toBe("1020")
  })

  test("rail width is remembered per panel and restored on tab switch", async () => {
    const host = mount()
    await flush()
    const root = () => host.querySelector<HTMLElement>("[data-codepuppy-session-workspace]")!
    const rail = () => host.querySelector<HTMLElement>("[data-codepuppy-session-rail-host]")!
    const grip = () => host.querySelector<HTMLElement>(".a-swk-rail-grip")!
    Object.defineProperty(root(), "clientWidth", { value: 1200, configurable: true })
    window.dispatchEvent(new Event("resize"))
    await flush()

    grip().dispatchEvent(pointer("pointerdown", 1000))
    window.dispatchEvent(pointer("pointermove", 900))
    window.dispatchEvent(pointer("pointerup", 900))
    await flush()
    expect(rail().style.width).toBe("500px")

    // Per-panel memory: the files panel keeps its own width.
    host.querySelector<HTMLButtonElement>("[data-codepuppy-session-rail-tab='files']")!.click()
    await flush()
    expect(rail().style.width).toBe("400px")

    // Keyboard resize on the separator, clamped at the floor.
    grip().dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowRight", bubbles: true, cancelable: true }))
    await flush()
    expect(rail().style.width).toBe("384px")
    expect(JSON.parse(localStorage.getItem("codepuppy-session-rail-widths-v1")!)).toEqual({ review: 500, files: 384 })

    // Back to review: remembered width is restored.
    host.querySelector<HTMLButtonElement>("[data-codepuppy-session-rail-tab='review']")!.click()
    await flush()
    expect(rail().style.width).toBe("500px")
  })

  test("arrow keys move between enabled tabs only", async () => {
    const host = mount()
    await flush()
    const tab = (kind: string) => host.querySelector<HTMLButtonElement>(`[data-codepuppy-session-rail-tab='${kind}']`)!

    tab("review").dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowRight", bubbles: true, cancelable: true }))
    await flush()
    expect(tab("files").classList.contains("a-swk-rail-tab--on")).toBe(true)

    tab("files").dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowLeft", bubbles: true, cancelable: true }))
    await flush()
    expect(tab("review").classList.contains("a-swk-rail-tab--on")).toBe(true)

    tab("review").dispatchEvent(new KeyboardEvent("keydown", { key: "End", bubbles: true, cancelable: true }))
    await flush()
    expect(tab("artifacts").classList.contains("a-swk-rail-tab--on")).toBe(true)
  })

  test("C21 AC2: every question group carries its own name", async () => {
    const host = mountQuestion()
    await flush()

    const groups = [...host.querySelectorAll<HTMLElement>("[role='radiogroup']")]
    expect(groups).toHaveLength(2)
    // 两组选项标签一模一样(是 / 否)。组自己没有名字时,读屏进第二组只报「radio group, 是」,
    // 用户听不出在答哪道题 —— 名称必须来自可见的问题文本。
    const names = groups.map((group) => document.getElementById(group.getAttribute("aria-labelledby")!)?.textContent)
    expect(names).toEqual(["现在就发布吗?", "失败时自动回滚吗?"])

    // 多选组是 group/checkbox,不是 radiogroup;它同样带名字。
    const multiple = host.querySelectorAll<HTMLElement>(".a-swk-question-options[role='group']")
    expect(multiple).toHaveLength(1)
    expect(document.getElementById(multiple[0]!.getAttribute("aria-labelledby")!)?.textContent).toBe("包含哪些包?")
  })

  test("C21 AC2: a chosen radio cannot be un-chosen; arrows move the choice; multi-select still toggles", async () => {
    const host = mountQuestion()
    await flush()
    const key = (name: string) => new KeyboardEvent("keydown", { key: name, bubbles: true, cancelable: true })
    const group = (index: number) => [...host.querySelectorAll<HTMLElement>(".a-swk-question-options")][index]!
    const radios = (index: number) => [...group(index).querySelectorAll<HTMLButtonElement>("button")]
    const checked = (index: number) =>
      radios(index)
        .filter((button) => button.getAttribute("aria-checked") === "true")
        .map((button) => button.textContent)

    // 未答时:组内仍只有一个 Tab 落点(首项),但一个都没选中。
    expect(checked(0)).toEqual([])
    // 比 textContent 而不是元素:元素数组不等时深比对会打印整棵 happy-dom 树。
    const tabbable = (index: number) =>
      radios(index)
        .filter((button) => button.tabIndex === 0)
        .map((button) => button.textContent)
    expect(tabbable(0)).toEqual(["是"])

    radios(0)[0]!.click()
    await flush()
    expect(checked(0)).toEqual(["是"])

    // APG:已选 radio 上的 Space 什么都不做。原生 button 把 Space/Enter 转成 click,
    // 所以这里的第二次 click 就是键盘上的那一下 —— 它不得把整组清空成「无答案」。
    radios(0)[0]!.click()
    await flush()
    expect(checked(0)).toEqual(["是"])

    // 移动即选中,焦点跟着走,Tab 落点始终只有一个。
    radios(0)[0]!.focus()
    radios(0)[0]!.dispatchEvent(key("ArrowDown"))
    await flush()
    expect(checked(0)).toEqual(["否"])
    expect(document.activeElement).toBe(radios(0)[1])
    expect(tabbable(0)).toEqual(["否"])

    // 第二组独立:第一组的作答不外溢。
    expect(checked(1)).toEqual([])

    // 多选组仍是 checkbox 语义:再点取消,且每个 checkbox 各自留在 Tab 序列里。
    radios(2)[0]!.click()
    radios(2)[1]!.click()
    await flush()
    expect(checked(2)).toEqual(["界面", "内核"])
    radios(2)[0]!.click()
    await flush()
    expect(checked(2)).toEqual(["内核"])
    expect(radios(2).every((button) => button.tabIndex === 0)).toBe(true)
  })

  test("C21 AC2: the rail tablist roves on ←→ and keeps one Tab landing point", async () => {
    const host = mount()
    await flush()
    const tab = (kind: string) => host.querySelector<HTMLButtonElement>(`[data-codepuppy-session-rail-tab='${kind}']`)!
    const key = (name: string, init: KeyboardEventInit = {}) =>
      new KeyboardEvent("keydown", { key: name, bubbles: true, cancelable: true, ...init })

    // 页签条是横排 flex(.a-swk-rail-tabs),所以键表就是 W3C 横向 tablist 的那张:←→ + Home/End。
    tab("review").dispatchEvent(key("ArrowRight"))
    await flush()
    expect(tab("files").classList.contains("a-swk-rail-tab--on")).toBe(true)
    expect(document.activeElement).toBe(tab("files"))

    tab("files").dispatchEvent(key("ArrowLeft"))
    await flush()
    expect(tab("review").classList.contains("a-swk-rail-tab--on")).toBe(true)

    // ↑↓ 属于纵向 tablist。横排页签条吞掉它就是把页面滚动抢走 —— 必须原样交还。
    const down = key("ArrowDown")
    tab("review").dispatchEvent(down)
    await flush()
    expect(down.defaultPrevented).toBe(false)
    expect(tab("review").classList.contains("a-swk-rail-tab--on")).toBe(true)

    // 带修饰键的方向键归系统(Cmd+→ 导航、VoiceOver 光标是 Ctrl+Option+方向键)。
    const vo = key("ArrowRight", { ctrlKey: true, altKey: true })
    tab("review").dispatchEvent(vo)
    await flush()
    expect(vo.defaultPrevented).toBe(false)
    expect(tab("review").classList.contains("a-swk-rail-tab--on")).toBe(true)

    // 整条页签条在 Tab 序列里只占一个落点(禁用页签也不例外)。
    const tabs = [...host.querySelectorAll<HTMLButtonElement>("[data-codepuppy-session-rail-tab]")]
    const landing = tabs
      .filter((element) => element.tabIndex === 0)
      .map((element) => element.dataset.codepuppySessionRailTab)
    expect(landing).toEqual(["review"])
    expect(tabs.filter((element) => element.tabIndex === -1)).toHaveLength(tabs.length - 1)

    // 非导航键原样放行:页签条不得吞掉 Escape / Tab。
    const escape = key("Escape")
    tab("review").dispatchEvent(escape)
    await flush()
    expect(escape.defaultPrevented).toBe(false)
    expect(tab("review").classList.contains("a-swk-rail-tab--on")).toBe(true)
  })

  // #905:一个右栏面板渲染期抛错,只能降级它自己的区域 —— composer(含未发送草稿)与时间线
  // 骨架必须原样留在 DOM 里,失败区域要给出可点击的重载动作。把 session-workspace-shell.tsx
  // 的分区边界改回单一整页边界(或彻底移除)时,这条用例必崩:探针触发的 throw 不再被任何
  // ErrorBoundary 拦下,会直接从 window.__codepuppyCrashProbe(...) 同步抛出,整条用例转红。
  test("#905 a crashing rail panel degrades only that region — composer and timeline survive, reload action appears", async () => {
    const host = mount()
    await flush()

    const composerStub = () => host.querySelector("[data-codepuppy-session-composer-stub]")
    const timelineHost = () => host.querySelector("[data-codepuppy-session-timeline-host]")
    const topbar = () => host.querySelector("[data-codepuppy-session-workspace-topbar]")
    const composerBefore = composerStub()
    const timelineBefore = timelineHost()
    expect(composerBefore).not.toBeNull()
    expect(timelineBefore).not.toBeNull()

    // Default lane is "review" and it is already mounted — crash it in place.
    window.__codepuppyCrashProbe?.("SessionPanelReview")
    await flush()

    // Composer, its (stub) draft node, timeline host, and topbar are the *same* DOM nodes —
    // proof the workspace never unmounted/remounted, unlike the old single full-page boundary.
    expect(composerStub()).toBe(composerBefore)
    expect(timelineHost()).toBe(timelineBefore)
    expect(topbar()).not.toBeNull()

    // The failed region itself shows a local reload action, scoped to that panel's host.
    const reviewPanelHost = host.querySelector("[data-codepuppy-session-rail-panel-host='review']")!
    expect(reviewPanelHost.querySelector("[data-harness-panel='review']")).toBeNull()
    const reloadButton = reviewPanelHost.querySelector<HTMLButtonElement>(".a-boundary-btn")
    expect(reloadButton).not.toBeNull()

    // Reload action recovers the region without touching the rest of the workspace. Clear the
    // probe first — same discipline as the CDP recipe in codepuppy-boundary.tsx's own header comment
    // (probe null, then click) — otherwise the remount would crash again on the same throw.
    window.__codepuppyCrashProbe?.(null)
    reloadButton!.click()
    await flush()
    expect(reviewPanelHost.querySelector("[data-harness-panel='review']")).not.toBeNull()
    expect(composerStub()).toBe(composerBefore)
  })
})

// ── REQ-159 `#1322` AC2:当前工作区写不进去时,在工作区层面告知(顶栏只读胶囊 + 弹层)────
// 两臂:集合内工作区(readonly=false,今天的样子)无标记;集合外(被围栏的引擎明确回报写被拒)有标记。
// 期望文案是设计稿文案表的**独立字面量**,不从 i18n dict 读回来。
describe("REQ-159 #1322 workspace read-only disclosure on the topbar (AC2)", () => {
  const pill = (host: HTMLElement) => host.querySelector<HTMLElement>("[data-codepuppy-workspace-readonly]")
  const pop = (host: HTMLElement) => host.querySelector<HTMLElement>("[data-codepuppy-workspace-readonly-pop]")

  test("inside the writable set (today's default): no pill, no popover", async () => {
    const host = mount()
    await flush()
    expect(host.querySelector("[data-codepuppy-session-workspace-topbar]")).not.toBeNull()
    expect(pill(host)).toBeNull()
    expect(pop(host)).toBeNull()
  })

  const reasons = [
    ["home-or-app-state", "主目录和 Code Puppy 自己的数据目录不能整个作为项目写入，请打开里面的具体文件夹。"],
    ["not-opened-by-you", "这个文件夹不是你在 Code Puppy 里亲手打开的，助手不会改动它；用「打开项目」选中它就能写入。"],
    ["grant-failed", "这个文件夹暂时写不进去，下次打开 Code Puppy 后即可写入。"],
    // SPEC-engine-config-fence BR-05 / 用户会碰到的限制第二条:受保护配置位置本身或其内的文件夹,一句、无按钮,位置与样式同上三句
    ["protected-config", "这个文件夹是 Code Puppy 或引擎存放配置的位置，对话里不能写入。"],
  ] as const
  for (const [reason, sentence] of reasons) test(`${reason}: residual disclosure is exactly one sentence without title, footnote or action`, async () => {
    const host = mount()
    runtime.setSessionWorkspaceSnapshot({ identity: { serverKey: "sidecar", directory: "/workspace", sessionID: "ses_idle" }, project: "workspace", title: "整理架构说明", activity: "running" })
    runtime.setSessionWorkspaceReadonly(true, reason)
    await flush()
    const status = host.querySelector<HTMLElement>("[data-codepuppy-session-status]")!
    const badge = pill(host)!
    expect(badge.textContent?.trim()).toBe("只读")
    expect(status.nextElementSibling?.contains(badge)).toBe(true)
    expect(pop(host)).toBeNull()
    badge.parentElement!.dispatchEvent(new MouseEvent("mouseenter", { bubbles: false }))
    await flush()
    expect(pop(host)!.textContent).toBe(sentence)
    expect(pop(host)!.querySelectorAll("p")).toHaveLength(1)
    expect(pop(host)!.querySelectorAll("b, button, .a-swk-readonly-footnote")).toHaveLength(0)
    badge.parentElement!.dispatchEvent(new MouseEvent("mouseleave", { bubbles: false }))
    await flush()
    expect(pop(host)).toBeNull()
    badge.click()
    await flush()
    expect(pop(host)!.textContent).toBe(sentence)
    badge.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }))
    await flush()
    expect(pop(host)).toBeNull()
    runtime.setSessionWorkspaceReadonly(false)
    await flush()
    expect(pill(host)).toBeNull()
  })
})


describe("SessionElicitationCard", () => {
  function mountElicitation(fields: readonly ElicitationField[], reply: (answer: McpElicitationReply) => Promise<void>, openLink = (_url: string) => {}) {
    const host = document.createElement("div")
    document.body.append(host)
    disposers.push(solidWeb.render(() => solid.createComponent(SessionElicitationCard, {
      request: { id: "form-card", sessionID: "ses_card", server: "docs", title: "Input", fields }, reply, openLink,
    }), host))
    return host
  }

  test.each(["accept", "decline", "cancel"] as const)("the %s button sends its exact action", async (action) => {
    const replies: McpElicitationReply[] = []
    const host = mountElicitation([{ key: "name", type: "string", default: "Ada" }], async answer => { replies.push(answer) })
    const buttons = host.querySelectorAll<HTMLButtonElement>(".a-swk-question-actions button")
    expect(buttons).toHaveLength(3)
    buttons[["accept", "decline", "cancel"].indexOf(action)]!.click()
    await flush()
    expect(replies).toEqual([action === "accept" ? { action, content: { name: "Ada" } } : { action }])
  })

  test("renders field descriptions alongside titles, including boolean labels", () => {
    const host = mountElicitation([
      { key: "name", type: "string", title: "Your name", description: "Use your full name" },
      { key: "consent", type: "boolean", title: "Consent", description: "Read the terms first" },
    ], async () => {})
    for (const text of ["Your name", "Use your full name", "Consent", "Read the terms first"]) expect(host.textContent).toContain(text)
  })

  test.each(["https://example.com/login", "http://localhost/login", "mailto:user@example.com", "javascript:alert(1)", "file:///tmp/private", "data:text/plain,private", "not a URL"])("external link guard validates %s", (url) => {
    const opened: string[] = []
    const host = mountElicitation([{ key: "elicitation", type: "external", url }], async () => {}, link => { opened.push(link) })
    host.querySelector<HTMLButtonElement>(".a-swk-question-options button")!.click()
    expect(opened).toEqual(url.startsWith("http:") || url.startsWith("https:") ? [url] : [])
  })

  test("a pending reply returns the card after 30 seconds and ignores the late result", async () => {
    jest.useFakeTimers()
    try {
      const pending = Promise.withResolvers<void>()
      const replies: McpElicitationReply[] = []
      const host = mountElicitation([{ key: "name", type: "string", default: "Ada" }], answer => { replies.push(answer); return pending.promise })
      const buttons = host.querySelectorAll<HTMLButtonElement>(".a-swk-question-actions button")
      buttons[0]!.click()
      expect([...buttons].every(button => button.disabled)).toBe(true)
      jest.advanceTimersByTime(29_999)
      expect(host.querySelector('[role="alert"]')).toBeNull()
      jest.advanceTimersByTime(1)
      expect([...buttons].every(button => !button.disabled)).toBe(true)
      expect(host.querySelector('[role="alert"]')).not.toBeNull()
      expect(host.querySelector<HTMLInputElement>("input")!.value).toBe("Ada")
      pending.resolve()
      await flush()
      expect(host.querySelector('[role="alert"]')).not.toBeNull()
      buttons[2]!.click()
      expect(replies).toEqual([{ action: "accept", content: { name: "Ada" } }, { action: "cancel" }])
    } finally {
      jest.useRealTimers()
    }
  })
})
