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

// ADR-058 决定 1:会话右栏是 features/preview 的 SessionRightRail —— 三个常驻页签「审查 | 文件 | 终端」(设计系统 Tabs,
// Kobalte 页签条)+ 唯一动态「预览」;没有「产物」页签。首页右栏仍是只有文件与终端的旧页签条(railTabs)。
const sessionTab = (host: HTMLElement, kind: string) => host.querySelector<HTMLButtonElement>(`.pv-rail-root .ui-tab[data-key='${kind}']`)!
const sessionTabs = (host: HTMLElement) =>
  [...host.querySelectorAll<HTMLElement>(".pv-rail-root .ui-tab")].map((tab) => {
    // 页签名之外还可能挂着运行点 / 角标(它们自带读屏文字),名称只取页签自己的文字。
    const name = tab.cloneNode(true) as HTMLElement
    name.querySelectorAll(".ui-status, .ui-badge").forEach((node) => node.remove())
    return { kind: tab.getAttribute("data-key"), label: name.textContent }
  })
const selected = (tab: HTMLElement) => tab.getAttribute("aria-selected") === "true"
/** Kobalte 的页签在指针按下时切换(与真实点击同一顺序)。 */
function press(element: HTMLElement) {
  element.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, cancelable: true, button: 0, pointerType: "mouse" }))
  element.dispatchEvent(new MouseEvent("mousedown", { bubbles: true, cancelable: true, button: 0 }))
  element.dispatchEvent(new PointerEvent("pointerup", { bubbles: true, cancelable: true, button: 0, pointerType: "mouse" }))
  element.click()
}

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
  test("conversation rail has the three resident pages in order: 审查 / 文件 / 终端 (no 产物 page)", async () => {
    const host = mount()
    await flush()
    expect(sessionTabs(host)).toEqual([
      { kind: "review", label: "审查" },
      { kind: "files", label: "文件" },
      { kind: "terminal", label: "终端" },
    ])
    expect(host.querySelector(".pv-rail-root .ui-tab[data-key='artifacts']")).toBeNull()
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
    press(sessionTab(host, "terminal"))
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

  // `#1946`(DESIGN-v033 §4.8,R1 audit):运行中按阶段说它在做什么(没有阶段 ⇒ 沿用「正在生成」),并显示该阶段真实已等待时长
  // (取阶段的 since),不编百分比、不设上限;时长每秒在变,对读屏隐藏,只让阶段变化被播报。
  test("running status names the current turn phase and shows how long it has been waiting, from the phase's real start", async () => {
    const host = mount()
    await flush()
    const status = () => host.querySelector<HTMLElement>("[data-codepuppy-session-status]")
    const runningIn = (phase: { kind: "admitted" | "awaiting-first-token" | "streaming" | "running-tool"; since: number; toolCallID?: string } | undefined) =>
      runtime.setSessionWorkspaceSnapshot({
        identity: { serverKey: "sidecar", directory: "/tmp/workspace", sessionID: "ses_running" },
        project: "workspace",
        title: "整理架构说明",
        activity: "running",
        ...(phase ? { phase: phase as never } : {}),
      })
    const elapsed = () => status()!.querySelector<HTMLElement>("[data-codepuppy-turn-phase]")!
    runningIn(undefined)
    await flush()
    expect(status()!.textContent).toBe("正在生成")
    runningIn({ kind: "admitted", since: Date.now() - 2_400 })
    await flush()
    expect(status()!.textContent).toBe("正在准备2 秒")
    runningIn({ kind: "awaiting-first-token", since: Date.now() - 12_400 })
    await flush()
    expect(status()!.textContent).toBe("等待回复12 秒")
    expect(elapsed().dataset.codepuppyTurnPhase).toBe("awaiting-first-token")
    expect(elapsed().getAttribute("aria-hidden")).toBe("true")
    runningIn({ kind: "streaming", since: Date.now() - 3_400 })
    await flush()
    expect(status()!.textContent).toBe("正在回复3 秒")
    runningIn({ kind: "running-tool", since: Date.now() - 125_000, toolCallID: "call_1" })
    await flush()
    expect(status()!.textContent).toBe("正在使用工具2 分 5 秒")
    expect(status()!.dataset.codepuppySessionStatus).toBe("running")
    expect(elapsed().getAttribute("aria-hidden")).toBe("true")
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

  test("resident tabs never dead-end while a lane has not landed its renderer: files is built in, terminal falls back", async () => {
    const host = mountPartial({ review: () => "review-only" })
    await flush()
    expect(sessionTabs(host).map((tab) => tab.kind)).toEqual(["review", "files", "terminal"])
    for (const kind of ["review", "files", "terminal"]) expect(sessionTab(host, kind).disabled).toBe(false)
    const topbarButtons = host.querySelectorAll<HTMLButtonElement>(".a-swk-panel-button")
    expect(topbarButtons[0]!.disabled).toBe(false)

    // 文件页签是右栏自带的(目录树 + 本次产出),不等某条车道接上渲染器。
    press(sessionTab(host, "files"))
    await flush()
    expect(host.querySelector(".pv-rail-root")!.getAttribute("data-rail-tab")).toBe("files")
    expect(selected(sessionTab(host, "files"))).toBe(true)

    // Terminal is never a dead tab: the shell carries the built-in C550 panel as fallback.
    press(sessionTab(host, "terminal"))
    await flush()
    expect(host.querySelector(".pv-rail-root")!.getAttribute("data-rail-tab")).toBe("terminal")
    expect(host.querySelector(".pv-rail-root [data-codepuppy-terminal-panel]")).not.toBeNull()
  })

  test("review badge and terminal dot follow the rail meta channels, fail-closed by default", async () => {
    const host = mount()
    await flush()
    const badge = () => sessionTab(host, "review").querySelector(".ui-badge.count")
    const dot = () => sessionTab(host, "terminal").querySelector("[aria-label='运行中']")

    // fail-closed:没有运行信号、工作区也没开终端 ⇒ 不画点。
    runtime.setSessionWorkspaceTerminalOpen(false)
    await flush()
    expect(badge()).toBeNull()
    expect(dot()).toBeNull()

    runtime.setSessionWorkspaceReviewCount(3)
    runtime.setSessionWorkspaceTerminalRunning(true)
    await flush()
    expect(badge()!.textContent).toBe("3")
    expect(dot()).not.toBeNull()

    runtime.setSessionWorkspaceReviewCount(0)
    runtime.setSessionWorkspaceTerminalRunning(false)
    await flush()
    expect(badge()).toBeNull()
    expect(dot()).toBeNull()

    // ADR-058:运行点 = 运行信号 或 这个工作区开着终端。开着 PTY 时即使不在运行也亮,PTY 清空后熄灭。
    runtime.setSessionWorkspaceTerminalOpen(true)
    await flush()
    expect(dot()).not.toBeNull()
    runtime.setSessionWorkspaceTerminalOpen(false)
    await flush()
    expect(dot()).toBeNull()
  })

  test("terminal dot aggregates the publisher registry; concurrent panels never clobber each other", async () => {
    // No railMeta at all — the shell must fall back to the panel-published projection.
    const host = mountPartial({ review: () => "review-only" })
    await flush()
    const dot = () => sessionTab(host, "terminal").querySelector("[aria-label='运行中']")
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
    press(sessionTab(host, "files"))
    await flush()
    expect(rail().style.width).toBe("400px")

    // Keyboard resize on the separator, clamped at the floor.
    grip().dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowRight", bubbles: true, cancelable: true }))
    await flush()
    expect(rail().style.width).toBe("384px")
    expect(JSON.parse(localStorage.getItem("codepuppy-session-rail-widths-v1")!)).toEqual({ review: 500, files: 384 })

    // Back to review: remembered width is restored.
    press(sessionTab(host, "review"))
    await flush()
    expect(rail().style.width).toBe("500px")
  })

  test("arrow keys move between the resident tabs", async () => {
    const host = mount()
    await flush()
    const tab = (kind: string) => sessionTab(host, kind)
    tab("review").focus()

    tab("review").dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowRight", bubbles: true, cancelable: true }))
    await flush()
    expect(selected(tab("files"))).toBe(true)

    tab("files").dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowLeft", bubbles: true, cancelable: true }))
    await flush()
    expect(selected(tab("review"))).toBe(true)

    tab("review").dispatchEvent(new KeyboardEvent("keydown", { key: "End", bubbles: true, cancelable: true }))
    await flush()
    expect(selected(tab("terminal"))).toBe(true)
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
    // ADR-058:会话右栏页签条是设计系统 Tabs(Kobalte 横向 tablist)。
    const tab = (kind: string) => sessionTab(host, kind)
    const key = (name: string, init: KeyboardEventInit = {}) =>
      new KeyboardEvent("keydown", { key: name, bubbles: true, cancelable: true, ...init })

    // 页签条是横排的,所以键表就是 W3C 横向 tablist 的那张:←→ + Home/End。
    tab("review").focus()
    tab("review").dispatchEvent(key("ArrowRight"))
    await flush()
    expect(selected(tab("files"))).toBe(true)
    expect(document.activeElement).toBe(tab("files"))

    tab("files").dispatchEvent(key("ArrowLeft"))
    await flush()
    expect(selected(tab("review"))).toBe(true)

    // ↑↓ 属于纵向 tablist。横排页签条吞掉它就是把页面滚动抢走 —— 必须原样交还。
    const down = key("ArrowDown")
    tab("review").dispatchEvent(down)
    await flush()
    expect(down.defaultPrevented).toBe(false)
    expect(selected(tab("review"))).toBe(true)

    // 带修饰键的方向键归系统(Cmd+→ 导航、VoiceOver 光标是 Ctrl+Option+方向键)。
    const vo = key("ArrowRight", { ctrlKey: true, altKey: true })
    tab("review").dispatchEvent(vo)
    await flush()
    expect(vo.defaultPrevented).toBe(false)
    expect(selected(tab("review"))).toBe(true)

    // 整条页签条在 Tab 序列里只占一个落点。
    const tabs = [...host.querySelectorAll<HTMLButtonElement>(".pv-rail-root .ui-tab")]
    const landing = tabs.filter((element) => element.tabIndex === 0).map((element) => element.getAttribute("data-key"))
    expect(landing).toEqual(["review"])
    expect(tabs.filter((element) => element.tabIndex === -1)).toHaveLength(tabs.length - 1)

    // 非导航键原样放行:页签条不得吞掉 Escape / Tab。
    const escape = key("Escape")
    tab("review").dispatchEvent(escape)
    await flush()
    expect(escape.defaultPrevented).toBe(false)
    expect(selected(tab("review"))).toBe(true)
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
    // ADR-058:审查正文在右栏的审查页签面板里(Kobalte 只挂当前页签的面板)。
    expect(selected(sessionTab(host, "review"))).toBe(true)
    const reviewPanelHost = host.querySelector(".pv-rail-root [role='tabpanel']")!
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


// ADR-058 决定 1:时间线卡片里的连接器应用只在右栏唯一「预览」页签打开(进前后历史),不另盖一层侧栏;
// 每次请求由预览页签向 main 开一次视图,卡片后续的工具数据按调用 id 找得到它。
describe("MCP App opens in the single preview tab", () => {
  test("a card's request opens the collapsed rail on 预览 with one main open; another session's request is ignored", async () => {
    const viewModule = await import("../src/renderer/codepuppy-ui/mcp/mcp-app-view")
    const api = (window as unknown as { api?: Record<string, unknown> }).api
    const acts: Array<{ action: string }> = []
    const owner = { directory: "/tmp/workspace", serverKey: "sidecar", sessionID: "ses_idle", toolCallID: "call_view" }
    ;(window as unknown as { api: Record<string, unknown> }).api = {
      ...api,
      nativeView: { place: async () => ({ ok: true }) },
      mcpView: {
        subscribe: () => () => {},
        act: async (action: { action: string }) => {
          acts.push(action)
          return { ok: true, viewId: "v1", view: { viewId: "v1", owner, resourceUri: "ui://reports/view", title: "销售图表", serverName: "BI", status: "open" } }
        },
      },
    }
    try {
      rightPanel.setRightPanelOpen(false)
      const host = mount()
      await flush()
      expect(host.querySelector("[data-codepuppy-session-rail-host]")).toBeNull()

      viewModule.requestMcpView({ owner: { ...owner, sessionID: "ses_other" }, resourceUri: "ui://reports/view" })
      await flush()
      expect(host.querySelector("[data-codepuppy-session-rail-host]")).toBeNull()
      expect(acts).toEqual([])

      viewModule.requestMcpView({ owner, resourceUri: "ui://reports/view", tool: { input: { range: "1d" } } })
      for (let i = 0; i < 5; i++) await flush()
      expect(rightPanel.rightPanelOpen()).toBe(true)
      expect(host.querySelector("[data-codepuppy-mcp-rail-host]")).toBeNull()
      expect(selected(sessionTab(host, "preview"))).toBe(true)
      expect(host.querySelector("[data-preview-source='McpAppDescriptor']")).not.toBeNull()
      expect(acts).toEqual([{ action: "open", owner, resourceUri: "ui://reports/view", tool: { input: { range: "1d" } } } as never])
      expect(viewModule.openedMcpView("call_view")).toBe("v1")

      // 离开这段会话:预览随会话身份卸下,main 里的视图关掉,卡片不再找得到它。
      runtime.setSessionWorkspaceSnapshot({ identity: { ...owner, sessionID: "ses_next" } as never, project: "workspace", title: "下一段", activity: "idle" })
      for (let i = 0; i < 3; i++) await flush()
      expect(acts.at(-1)).toEqual({ action: "close", viewId: "v1" } as never)
      expect(viewModule.openedMcpView("call_view")).toBeUndefined()
    } finally {
      rightPanel.setRightPanelOpen(false)
      ;(window as unknown as { api?: Record<string, unknown> }).api = api
    }
  })
})
