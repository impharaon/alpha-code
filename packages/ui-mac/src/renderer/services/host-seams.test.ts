// Slice 2c(#1910):自有宿主接缝的单元判据 —— shared 跨进程契约(审批指纹、菜单、主题)与 renderer services/stores 的纯逻辑。
// 进程内 Solid 是服务端构建(effect 不跑),所以 stores 只测导出的纯函数与信号状态;DOM 用 happy-dom。
import { GlobalRegistrator } from "@happy-dom/global-registrator"
import { afterAll, beforeAll, describe, expect, test } from "bun:test"
import { DESKTOP_MENU, DESKTOP_NATIVE_ENGLISH, DESKTOP_NATIVE_LOCALES, desktopMenuVisible, type DesktopMenuEntry } from "../../shared/desktop-menu-contract"
import { approveDirectoryBeforeReply, canonicalJson, prepareDirectoryWriteApproval, requestFingerprint } from "../../shared/permission-fingerprint"
import { resolveColorMode, resolveThemeVariant, type DesktopTheme } from "../../shared/theme-contract"
import type { WslServersEvent, WslServersPlatform, WslServersState } from "../../shared/wsl-types"
import { CODEPUPPY_THEME } from "../theme-codepuppy"
import { activeOptions, commandForKey, createCommandState, parseKeybind } from "../stores/commands"
import { closeFileTab, createLayoutState, openFileTab, parseFileTabs } from "../stores/layout"
import { watchWslServers } from "../stores/platform"
import { foldPtyEvent, nextActive, nextTerminalNumber, recoveryKey, terminalTitleNumber } from "../stores/terminal-channel"
import { applyThemeToRoot, readColorScheme } from "../stores/theme"
import { createTabsState, parseTabs, promoteDraft, type Tab } from "../stores/tabs"
import { patchMarkdown, splitMarkdownBlocks } from "./markdown-stream"
import * as markdownStream from "./markdown-stream"
import { normalizeLocale } from "./platform"
import { openPtyStream, ptyConnectURL, ptyRetryDelay, type PtyInfo } from "./pty-client"
import { terminalWriter } from "./terminal-renderer"

beforeAll(() => GlobalRegistrator.register())
afterAll(() => GlobalRegistrator.unregister())

const tick = () => new Promise((resolve) => setTimeout(resolve, 0))

function memoryStorage(initial: Record<string, string> = {}) {
  const data = new Map(Object.entries(initial))
  const writes: [string, string][] = []
  return {
    data,
    writes,
    getItem: async (key: string) => data.get(key) ?? null,
    setItem: async (key: string, value: string) => {
      writes.push([key, value])
      data.set(key, value)
    },
    removeItem: async (key: string) => void data.delete(key),
  }
}

describe("permission fingerprint (shared, ADR-033 receipt snapshot)", () => {
  const request = {
    id: "per_1",
    sessionID: "ses_1",
    permission: "external_directory",
    patterns: ["/tmp/a/*"],
    always: ["/tmp/a/*"],
    metadata: { access: "write", targets: [{ z: 1, a: undefined, b: "x" }], ü: "ö" },
    tool: { messageID: "msg_1", callID: "call_1" },
  }

  test("canonical JSON sorts keys, drops undefined and keeps array order", () => {
    expect(canonicalJson({ b: [3, 1], a: undefined, c: { y: 1, x: null } })).toBe('{"b":[3,1],"c":{"x":null,"y":1}}')
    expect(() => canonicalJson({ a: () => 1 })).toThrow("non-JSON")
  })

  test("fingerprint matches the vector the engine adapter produced for the same request", async () => {
    expect(await requestFingerprint(request)).toBe("0913922fd0537981667df97374cffe7e7feba65c602620517c81bb846d883465")
    expect(await requestFingerprint({ ...request, tool: undefined })).toBe("44a291f287376488cc1fb1d646da4b9ad38ab803afd25b48b4c469ac30acf246")
    expect(await requestFingerprint({ ...request, patterns: ["/tmp/b/*"] })).not.toBe(await requestFingerprint(request))
  })

  test("directory approval runs only for the clicked decision, same origin, until withdrawn", async () => {
    const runs: string[] = []
    const withdraw = prepareDirectoryWriteApproval("http://127.0.0.1:4096/api", "per_9", "once", async () => void runs.push("approve"))
    await approveDirectoryBeforeReply("http://127.0.0.1:4096", { requestID: "per_9", decision: "reject" })
    await approveDirectoryBeforeReply("http://127.0.0.1:4096", { requestID: "per_9", decision: "always" })
    await approveDirectoryBeforeReply("http://127.0.0.1:5000", { requestID: "per_9", decision: "once" })
    expect(runs).toEqual([])
    await approveDirectoryBeforeReply("http://127.0.0.1:4096/other", { requestID: "per_9", decision: "once" })
    expect(runs).toEqual(["approve"])
    withdraw()
    await approveDirectoryBeforeReply("http://127.0.0.1:4096", { requestID: "per_9", decision: "once" })
    expect(runs).toEqual(["approve"])
  })
})

describe("desktop menu contract (shared)", () => {
  const items = (platform: "macos" | "windows") =>
    DESKTOP_MENU.filter((menu) => desktopMenuVisible(menu, platform)).flatMap((menu) => (menu.items ?? []).filter((entry) => desktopMenuVisible(entry, platform)))

  test("every label key has English copy", () => {
    const keys = DESKTOP_MENU.flatMap((menu) => [menu.labelKey, ...(menu.items ?? []).flatMap((entry: DesktopMenuEntry) => (entry.type === "item" && entry.labelKey ? [entry.labelKey] : []))])
    for (const key of keys) expect(DESKTOP_NATIVE_ENGLISH[key]).toBeString()
    expect(DESKTOP_NATIVE_LOCALES).toHaveLength(62)
  })

  test("platform filter: settings lives in the macOS app menu, in File on Windows", () => {
    expect(DESKTOP_MENU.filter((menu) => desktopMenuVisible(menu, "windows")).map((menu) => menu.id)).not.toContain("app")
    const settings = (platform: "macos" | "windows") => items(platform).filter((entry) => entry.type === "item" && entry.command === "settings.open")
    expect(settings("windows")).toEqual([expect.objectContaining({ accelerator: { windows: "Ctrl+," } })])
    expect(settings("macos")).toEqual([expect.objectContaining({ accelerator: { macos: "Cmd+," } })])
  })
})

describe("theme contract (shared) and theme store", () => {
  const oc2: DesktopTheme = {
    name: "OC-2",
    id: "oc-2",
    light: { palette: { neutral: "#f7f7f7", ink: "#171311", primary: "#dcde8d", success: "#12c905", warning: "#ffdc17", error: "#fc533a", info: "#a753ae" } },
    dark: { palette: { neutral: "#1f1f1f", ink: "#f1ece8", primary: "#fab283", success: "#12c905", warning: "#fcd53a", error: "#fc533a", info: "#edb2f1" } },
  }

  test("window background equals the old resolver's background-base", () => {
    expect(resolveThemeVariant(CODEPUPPY_THEME.light, false)["background-base"]).toBe("#ffffff")
    expect(resolveThemeVariant(CODEPUPPY_THEME.dark, true)["background-base"]).toBe("#050507")
    expect(resolveThemeVariant(oc2.light, false)["background-base"]).toBe("#f8f8f8")
  })

  test("override wins; palette with seeds is rejected", () => {
    expect(resolveThemeVariant({ ...oc2.light, overrides: { "background-base": "#123456" } }, false)["background-base"]).toBe("#123456")
    expect(() => resolveThemeVariant({ ...oc2.light, seeds: {} } as never, false)).toThrow("both")
  })

  test("color scheme resolves and lands on the root element", () => {
    expect(resolveColorMode("system", true)).toBe("dark")
    expect(resolveColorMode("light", true)).toBe("light")
    expect(readColorScheme({ getItem: () => "bogus", setItem: () => {} })).toBe("system")
    applyThemeToRoot(document.documentElement, "alpha", "dark")
    expect(document.documentElement.dataset.theme).toBe("alpha")
    expect(document.documentElement.dataset.colorScheme).toBe("dark")
  })
})

describe("markdown stream (marked + DOMPurify + morphdom islands)", () => {
  // 净化本身不在这里测:happy-dom 下 DOMPurify 的节点遍历读到的 tagName 为空,什么都删不掉(假阴性);
  // 净化在真 Chromium 里核过一次(#1910 2c 回执的一次性命令),组件真渲染的判据随 2d 消费方切换。
  // #1921 R1:净化器本身在 happy-dom 里跑不准(见上),这里钉它用的两条判定;接进 DOMPurify 钩子的那一下在真 Chrome 里核。
  test("#1921 R1 file:// survives only on <a href> (the answer-body click handler resolves it); external means http(s)://", () => {
    const keeps = (markdownStream as Record<string, unknown>).keepsWorkspaceFileHref as (tag: string, attr: string, value: string) => boolean
    const external = (markdownStream as Record<string, unknown>).isExternalHref as (href: string) => boolean
    expect(keeps("A", "href", "file:///p/docs/a.md")).toBe(true)
    expect(keeps("a", "href", "FILE:///p/docs/a.md")).toBe(true)
    expect(keeps("IMG", "src", "file:///etc/x.png")).toBe(false)
    expect(keeps("A", "xlink:href", "file:///p/a.md")).toBe(false)
    expect(keeps("A", "href", "javascript:alert(1)")).toBe(false)
    expect(external("https://example.com/a")).toBe(true)
    expect(external("HTTP://example.com")).toBe(true)
    expect(external("http:report.md")).toBe(false)
    expect(external("https:/x")).toBe(false)
    expect(external("docs/a.md")).toBe(false)
  })

  test("an open rich fence while streaming is plain code; closed it becomes an island", () => {
    const open = "intro\n\n```mermaid\ngraph TD\nA-->B"
    expect(splitMarkdownBlocks(open, true).map((block) => block.kind)).toEqual(["prose", "code"])
    expect(splitMarkdownBlocks(`${open}\n\`\`\`\n`, true).map((block) => block.kind)).toEqual(["prose", "island"])
  })

  test("unchanged island survives updates; replaced and removed islands are discarded", () => {
    const container = document.createElement("div")
    const discarded: string[] = []
    const hooks = { onIslandDiscard: (element: HTMLElement) => void discarded.push(element.dataset.island!) }
    const chart = '```chart\n{"type":"bar","labels":["a"],"series":[{"name":"s","values":[1]}]}\n```'
    patchMarkdown(container, splitMarkdownBlocks(`hello\n\n${chart}\n\ntail`, false), hooks)
    const island = container.querySelector<HTMLElement>("[data-island]")!
    const firstKey = island.dataset.island!
    island.appendChild(document.createElement("canvas"))
    const first = container.children[0]

    patchMarkdown(container, splitMarkdownBlocks(`hello\n\n${chart}\n\ntail grows`, true), hooks)
    expect(container.querySelector("[data-island]")).toBe(island)
    expect(island.querySelector("canvas")).not.toBeNull()
    expect(container.children[0]).toBe(first)
    expect(discarded).toEqual([])

    patchMarkdown(container, splitMarkdownBlocks(`hello\n\nmore\n\n${chart}\n\ntail grows`, false), hooks)
    expect(container.querySelector("[data-island]")).toBe(island)
    expect(island.querySelector("canvas")).not.toBeNull()
    expect(discarded).toEqual([])

    patchMarkdown(container, splitMarkdownBlocks(`hello\n\nmore\n\n${chart.replace('"a"', '"b"')}\n\ntail grows`, false), hooks)
    expect(discarded).toEqual([firstKey])
    expect(container.querySelector<HTMLElement>("[data-island]")!.dataset.island).not.toBe(firstKey)

    patchMarkdown(container, splitMarkdownBlocks("hello", false), hooks)
    expect(discarded).toHaveLength(2)
    expect(container.children).toHaveLength(1)

    patchMarkdown(container, [], hooks)
    expect(container.children).toHaveLength(0)
  })
})

describe("pty client", () => {
  const endpoint = (fetch: typeof globalThis.fetch) => ({ url: "http://127.0.0.1:4096", directory: "/w", fetch })

  test("connect URL and retry delay", () => {
    expect(ptyConnectURL({ url: "https://h:1", directory: "/a b" }, "pty_1", 7, "t").toString()).toBe(
      "wss://h:1/api/pty/pty_1/connect?location%5Bdirectory%5D=%2Fa+b&cursor=7&ticket=t",
    )
    expect([0, 1, 2, 3, 4, 9].map(ptyRetryDelay)).toEqual([250, 500, 1000, 2000, 4000, 4000])
  })

  test("streams data, honours control-frame cursors and resumes from the cursor after a drop", async () => {
    const urls: string[] = []
    const sockets: { emit(type: string, event: unknown): void; closed?: number }[] = []
    let status: PtyInfo["status"] = "running"
    const fetch = (async (input: URL) => {
      const path = input.pathname
      if (path.endsWith("/connect-token")) return Response.json({ data: { ticket: `t${urls.length}` } })
      return Response.json({ data: { id: "pty_1", status } })
    }) as unknown as typeof globalThis.fetch
    const scheduled: (() => void)[] = []
    const data: string[] = []
    let failed: unknown
    const stream = openPtyStream(endpoint(fetch), "pty_1", {
      onData: (text) => void data.push(text),
      onFail: (error) => void (failed = error),
      schedule: (fn) => scheduled.push(fn),
      socket(url) {
        urls.push(url.toString())
        const listeners = new Map<string, (event: unknown) => void>()
        const socket = {
          readyState: 1,
          binaryType: "blob" as BinaryType,
          send() {},
          close(code: number) {
            socketState.closed = code
          },
          addEventListener: (type: string, fn: (event: unknown) => void) => void listeners.set(type, fn),
          removeEventListener() {},
        }
        const socketState = { emit: (type: string, event: unknown) => listeners.get(type)?.(event), closed: undefined as number | undefined }
        sockets.push(socketState)
        return socket as never
      },
    })
    await tick()
    sockets[0]!.emit("message", { data: "abc" })
    expect(stream.cursor()).toBe(3)
    const control = new Uint8Array([0, ...new TextEncoder().encode('{"cursor":40}')]).buffer
    sockets[0]!.emit("message", { data: control })
    expect(data).toEqual(["abc"])
    expect(stream.cursor()).toBe(40)

    sockets[0]!.emit("close", { code: 1006 })
    expect(scheduled).toHaveLength(1)
    scheduled.shift()!()
    await tick()
    await tick()
    expect(urls[1]).toContain("cursor=40")

    status = "exited"
    sockets[1]!.emit("close", { code: 1011 })
    scheduled.shift()!()
    await tick()
    expect(failed).toBeInstanceOf(Error)
    expect(urls).toHaveLength(2)
  })
})

describe("window stores: tabs, layout, commands, terminal, platform", () => {
  test("tabs parse drops bad and duplicate entries; promote keeps position", () => {
    const raw = JSON.stringify([{ type: "session", server: "s", sessionId: "1" }, { type: "session", server: "s", sessionId: "1" }, { type: "draft", draftID: "d", server: "s", directory: "/w" }, { type: "x" }, 3])
    const tabs = parseTabs(raw)
    expect(tabs).toHaveLength(2)
    expect(promoteDraft(tabs, "d", { server: "s", sessionId: "2" })[1]).toEqual({ type: "session", server: "s", sessionId: "2", directory: "/w" } satisfies Tab)
    expect(parseTabs("{")).toEqual([])
  })

  test("tabs: changes made before storage loads land on top of the loaded list and persist after", async () => {
    const storage = memoryStorage({ tabs: JSON.stringify([{ type: "session", server: "s", sessionId: "1" }]) })
    const state = createTabsState(storage, () => "draft_1")
    const draft = state.newDraft({ server: "s", directory: "/w" })
    expect(storage.writes).toEqual([])
    await tick()
    expect(state.ready()).toBe(true)
    expect(state.all().map((tab) => (tab.type === "draft" ? tab.draftID : tab.sessionId))).toEqual(["1", "draft_1"])
    // 读回之前的改动(冷启动深链打开的页签)一读回就写进存储,不等下一次改动。
    expect(JSON.parse(storage.data.get("tabs")!).map((tab: Tab) => (tab.type === "draft" ? tab.draftID : tab.sessionId))).toEqual(["1", "draft_1"])
    state.updateDraft(draft.draftID, { directory: "/other" })
    expect(state.draft("draft_1")?.directory).toBe("/other")
    expect(JSON.parse(storage.writes.at(-1)![1])).toHaveLength(2)
  })

  test("tabs: when the stored list cannot be read, changes made before that still persist", async () => {
    const storage = { ...memoryStorage(), getItem: async () => Promise.reject(new Error("unreadable")) }
    const state = createTabsState(storage, () => "draft_1")
    state.newDraft({ server: "s", directory: "/w" })
    await tick()
    expect(state.ready()).toBe(true)
    expect(JSON.parse(storage.data.get("tabs")!)).toEqual([{ type: "draft", draftID: "draft_1", server: "s", directory: "/w" }])
  })

  test("tabs.recent: the tab being looked at is written as { key } next to the tab list, once per change", async () => {
    const storage = memoryStorage()
    const state = createTabsState(storage, () => "draft_1")
    await tick()
    const draft = state.newDraft({ server: "sidecar", directory: "/w" })
    state.markRecent(draft)
    state.markRecent(draft)
    state.markRecent({ type: "session", server: "sidecar", sessionId: "ses_1", directory: "/p" })
    const recent = storage.writes.filter(([key]) => key === "tabs.recent").map(([, value]) => JSON.parse(value))
    expect(recent).toEqual([{ key: "draft:draft_1" }, { key: "sidecar\nses_1" }])
  })

  test("layout file tabs: neighbour takes over on close, per-session persistence", async () => {
    expect(closeFileTab({ all: ["a", "b", "c"], active: "b" }, "b")).toEqual({ all: ["a", "c"], active: "c" })
    expect(closeFileTab({ all: ["a", "b"], active: "b" }, "b")).toEqual({ all: ["a"], active: "a" })
    expect(openFileTab({ all: ["a"] }, "a")).toEqual({ all: ["a"], active: "a" })
    expect(parseFileTabs(JSON.stringify({ k: { all: ["x", "x", 1], active: "y" }, e: { all: [] } }))).toEqual({ k: { all: ["x"] } })
    const storage = memoryStorage()
    const layout = createLayoutState(storage)
    await tick()
    const tabs = layout.tabs("session-1")
    tabs.open("src/a.ts")
    tabs.open("src/b.ts")
    tabs.close("src/b.ts")
    expect(tabs.all()).toEqual(["src/a.ts"])
    expect(layout.tabs("session-2").all()).toEqual([])
    expect(JSON.parse(storage.data.get("file-tabs")!)).toEqual({ "session-1": { all: ["src/a.ts"], active: "src/a.ts" } })
  })

  test("commands: mod maps per platform, later registration wins, editable fields need a modifier, modal blocks keys", () => {
    expect(parseKeybind("mod+comma,ctrl+k", true)).toEqual([
      { key: "comma", ctrl: false, meta: true, shift: false, alt: false },
      { key: "k", ctrl: true, meta: false, shift: false, alt: false },
    ])
    expect(parseKeybind("mod+b", false)[0]).toMatchObject({ ctrl: true, meta: false })
    const ran: string[] = []
    let modal = false
    const state = createCommandState(true, () => modal)
    state.register("shell", () => [{ id: "sidebar.toggle", title: "a", keybind: "mod+b", onSelect: () => void ran.push("shell") }])
    const dispose = state.register("shell", () => [{ id: "sidebar.toggle", title: "b", keybind: "mod+b", onSelect: () => void ran.push("leaf") }])
    state.register("x", () => [{ id: "off", title: "off", disabled: true, onSelect: () => void ran.push("off") }])
    expect(activeOptions([]).length).toBe(0)
    state.trigger("sidebar.toggle")
    state.trigger("off")
    dispose()
    state.trigger("sidebar.toggle")
    expect(ran).toEqual(["leaf", "shell"])
    const key = { key: "b", metaKey: true, ctrlKey: false, shiftKey: false, altKey: false }
    expect(commandForKey(state.options(), { ...key, metaKey: false }, true, true)).toBeUndefined()
    expect(commandForKey(state.options(), key, true, true)?.id).toBe("sidebar.toggle")
    modal = true
    state.handleKeyDown(new KeyboardEvent("keydown", { key: "b", metaKey: true }))
    expect(ran).toHaveLength(2)
    modal = false
    state.handleKeyDown(new KeyboardEvent("keydown", { key: "b", metaKey: true }))
    expect(ran).toHaveLength(3)
  })

  test("terminal writer coalesces a burst into one write and flushes after the last write lands", () => {
    const writes: string[] = []
    const pendingDone: (() => void)[] = []
    const runs: (() => void)[] = []
    const writer = terminalWriter((data, done) => {
      writes.push(data)
      pendingDone.push(done)
    }, (run) => void runs.push(run))
    writer.push("a")
    writer.push("b")
    expect(runs).toHaveLength(1)
    runs.shift()!()
    expect(writes).toEqual(["ab"])
    writer.push("c")
    let flushed = false
    writer.flush(() => void (flushed = true))
    expect(flushed).toBe(false)
    pendingDone.shift()!()
    runs.shift()!()
    expect(writes).toEqual(["ab", "c"])
    expect(flushed).toBe(false)
    pendingDone.shift()!()
    expect(flushed).toBe(true)
  })

  test("terminal sessions: titles, numbering, events and active hand-over", () => {
    expect(terminalTitleNumber("终端 3")).toBe(3)
    expect(terminalTitleNumber("Terminal 03")).toBeUndefined()
    expect(terminalTitleNumber("build")).toBeUndefined()
    const pty = (id: string, titleNumber: number) => ({ id, title: `Terminal ${titleNumber}`, titleNumber })
    expect(nextTerminalNumber([pty("a", 1), pty("b", 3)])).toBe(2)
    expect(recoveryKey(pty("a", 2))).toBe(recoveryKey({ id: "replacement", title: "Terminal 2", titleNumber: 2 }))
    expect(recoveryKey({ id: "x", title: "build", titleNumber: 0 })).toBe("build")
    const info: PtyInfo = { id: "c", title: "Terminal 2", command: "/bin/zsh", args: [], cwd: "/w", status: "running", pid: 1 }
    const list = foldPtyEvent([pty("a", 1)], { type: "pty.created", info })
    expect(list.map((item) => item.id)).toEqual(["a", "c"])
    expect(foldPtyEvent(list, { type: "pty.exited", id: "a" }).map((item) => item.id)).toEqual(["c"])
    expect(nextActive(list, "a", "a")).toBe("c")
    expect(nextActive(list, "c", "c")).toBe("a")
    expect(nextActive(list, "c", "a")).toBe("a")
  })

  test("platform: locale fallback and WSL snapshot never overwrites a newer event", async () => {
    expect(normalizeLocale("zh")).toBe("zh")
    expect(normalizeLocale("xx")).toBe("en")
    const state = (pendingRestart: boolean) => ({ pendingRestart }) as WslServersState
    let emit: (event: WslServersEvent) => void = () => {}
    let resolve: (value: WslServersState) => void = () => {}
    const api = {
      subscribe: (cb: (event: WslServersEvent) => void) => {
        emit = cb
        return () => {}
      },
      getState: () => new Promise<WslServersState>((done) => (resolve = done)),
    } as unknown as WslServersPlatform
    const seen: boolean[] = []
    const stop = watchWslServers(api, (next) => void seen.push(next.pendingRestart))
    emit({ type: "state", state: state(true) })
    resolve(state(false))
    await tick()
    expect(seen).toEqual([true])
    stop()
    emit({ type: "state", state: state(false) })
    expect(seen).toEqual([true])
  })
})
